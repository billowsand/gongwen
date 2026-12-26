//! 访问模型服务的 HTTP 客户端。
//!
//! 起草、复核、知识库的 embedding / rerank 都从这里拿客户端，代理设置只在
//! 这一处生效。代理配置放在进程级的全局里，而不是一路传进各个调用点：请求
//! 散在后台线程里，每个入口手里只有自己那份接口配置，为了代理把 [`AppConfig`]
//! 一路穿下去不值当。
//!
//! [`AppConfig`]: crate::models::AppConfig

use crate::models::{ProxyConfig, ProxyMode};
use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use reqwest::{NoProxy, Proxy, Url};
use std::net::IpAddr;
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

static PROXY: LazyLock<RwLock<ProxyConfig>> = LazyLock::new(Default::default);
static CLIENTS: LazyLock<RwLock<std::collections::HashMap<ClientCacheKey, Client>>> =
    LazyLock::new(Default::default);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ClientCacheKey {
    mode: u8,
    url: String,
    bypass: String,
    loopback: bool,
    kind: u8,
    timeout_seconds: u64,
}

/// 缓存上限：正常只有几种超时桶；异常按接口逐个配超时时清空重建，防无限膨胀。
const MAX_CACHED_CLIENTS: usize = 64;

/// 支持的代理协议。`socks5h` 让代理端解析域名，本机 DNS 不可信时用它。
const SCHEMES: [&str; 6] = ["http", "https", "socks4", "socks4a", "socks5", "socks5h"];

/// 模型服务、检索服务一次响应体的上限。
///
/// 这些服务地址由用户配置，但内网中转、代理出错时可能吐出没完没了的数据；
/// 不设上限，整段读进内存会把界面拖死。正常的 Chat Completions、embedding
/// 批次都远小于它。
#[cfg(feature = "ai-workbench")]
pub(crate) const MAX_RESPONSE_BYTES: u64 = 32 * 1024 * 1024;
/// 流式响应单行（一个 SSE 事件）的上限：没有换行的「一行」不能无限长。
#[cfg(feature = "ai-workbench")]
pub(crate) const MAX_STREAM_LINE_BYTES: u64 = 16 * 1024 * 1024;
/// 出错时的响应体只用来给人看，截到这么长就够了。
#[cfg(feature = "ai-workbench")]
const MAX_ERROR_BODY_BYTES: u64 = 64 * 1024;

/// 读响应体，超过 [`MAX_RESPONSE_BYTES`] 就报错，不整段读进内存。
#[cfg(feature = "ai-workbench")]
pub(crate) fn read_body(response: reqwest::blocking::Response) -> Result<String> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("读取响应失败")?;
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        bail!(
            "响应超过 {} MB 上限，已停止读取",
            MAX_RESPONSE_BYTES / 1024 / 1024
        );
    }
    String::from_utf8(bytes).context("响应不是 UTF-8 文本")
}

/// 读出错时的响应体：最多读 [`MAX_ERROR_BODY_BYTES`]，读不到就给空串。
#[cfg(feature = "ai-workbench")]
pub(crate) fn read_error_body(response: reqwest::blocking::Response) -> String {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    let _ = response.take(MAX_ERROR_BODY_BYTES).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// 换上新的代理配置，此后新建的客户端按它走。界面每帧调一次，没变时只读
/// 不写，不跟后台线程抢写锁。
pub fn set_proxy(config: &ProxyConfig) {
    if *PROXY.read().unwrap_or_else(|e| e.into_inner()) == *config {
        return;
    }
    *PROXY.write().unwrap_or_else(|e| e.into_inner()) = config.clone();
    // 旧代理的连接池不再复用；释放它们，避免后台长连接一直挂到代理上。
    CLIENTS.write().unwrap_or_else(|e| e.into_inner()).clear();
}

fn current_proxy() -> ProxyConfig {
    PROXY.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// 从当前代理配置派生 host 子进程要用的环境变量。
///
/// Pi 的 Node host 在最小环境里运行（`env_clear` 后只放运行必需项），代理设置
/// 不会自己传过去：不显式下发的话，开着代理的机器上 Pi 会连不上模型服务。
#[cfg(feature = "ai-workbench")]
pub(crate) fn proxy_env(config: &ProxyConfig) -> Vec<(String, String)> {
    proxy_env_from(config.mode, &config.url, &config.bypass, |name| {
        std::env::var(name).ok()
    })
}

/// 纯换算：`lookup` 由调用方给（生产读进程环境，测试直接给固定值），
/// 免得单测改进程环境变量与并行用例互相踩。
#[cfg(any(test, feature = "ai-workbench"))]
fn proxy_env_from(
    mode: ProxyMode,
    url: &str,
    bypass: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = Vec::new();
    match mode {
        ProxyMode::Custom => {
            for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
                push_proxy_env(&mut env, name, url);
            }
            push_proxy_env(&mut env, "NO_PROXY", bypass);
            // Node / undici 只认小写变量名，两种写法各给一份。
            for name in ["http_proxy", "https_proxy", "all_proxy"] {
                push_proxy_env(&mut env, name, url);
            }
            push_proxy_env(&mut env, "no_proxy", bypass);
            push_proxy_env(&mut env, "NODE_USE_ENV_PROXY", "1");
        }
        // 明确直连：host 侧已经 env_clear，不继承系统代理；这里再把绕过写死。
        ProxyMode::Direct => {
            push_proxy_env(&mut env, "NO_PROXY", "*");
            push_proxy_env(&mut env, "no_proxy", "*");
        }
        // 跟随系统：把当前进程从系统代理读到的变量原样转发给 host。
        ProxyMode::System => {
            for name in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "NO_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
                "no_proxy",
            ] {
                if let Some(value) = lookup(name) {
                    push_proxy_env(&mut env, name, &value);
                }
            }
        }
    }
    env
}

/// 只收非空值，同名只留第一次出现的。
#[cfg(any(test, feature = "ai-workbench"))]
fn push_proxy_env(env: &mut Vec<(String, String)>, name: &str, value: &str) {
    let value = value.trim();
    if value.is_empty() || env.iter().any(|(saved, _)| saved.as_str() == name) {
        return;
    }
    env.push((name.to_string(), value.to_string()));
}

/// 为访问 `target`（接口地址）建一个客户端。
pub fn client(target: &str, timeout_seconds: u64) -> Result<Client> {
    client_with_proxy(&current_proxy(), target, timeout_seconds)
}

/// 数据接口只能访问用户配置的地址，不能把自定义鉴权头或请求体转发到重定向目标。
#[cfg(feature = "ai-workbench")]
pub(crate) fn api_client(target: &str, timeout_seconds: u64) -> Result<Client> {
    cached_client(
        &current_proxy(),
        target,
        timeout_seconds,
        1,
        Client::builder()
            .timeout(Duration::from_secs(timeout_seconds.max(5)))
            .redirect(reqwest::redirect::Policy::none()),
    )
}

/// 流式请求的连接超时。连不上就该立刻报，不必等生成上限。
#[cfg(feature = "ai-workbench")]
const STREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 为流式补全建一个客户端。
///
/// 不能沿用 [`client`]：reqwest blocking 只有 `timeout` 与 `connect_timeout`，没有
/// 读超时，而 `timeout` 管的是从连接到读完响应体的**总时长**。流式请求照搬它，
/// 一篇长稿会在生成中途被掐断。这里只把连接卡紧，总时长放宽到原设置的四倍
/// （至少十分钟）作最后保险；中途要停由用户点停止。
#[cfg(feature = "ai-workbench")]
pub fn stream_client(target: &str, timeout_seconds: u64) -> Result<Client> {
    let total = Duration::from_secs((timeout_seconds.max(5) * 4).max(600));
    cached_client(
        &current_proxy(),
        target,
        timeout_seconds,
        2,
        Client::builder()
            .connect_timeout(STREAM_CONNECT_TIMEOUT)
            .timeout(total),
    )
}

pub(crate) fn client_with_proxy(
    config: &ProxyConfig,
    target: &str,
    timeout_seconds: u64,
) -> Result<Client> {
    cached_client(
        config,
        target,
        timeout_seconds,
        0,
        Client::builder().timeout(Duration::from_secs(timeout_seconds.max(5))),
    )
}

/// 按代理/直连对象/客户端种类/超时桶复用 `Client`：reqwest 的连接池挂在 `Client` 内部，
/// 每次新建等于每次重起内部运行时并放弃 Keep-Alive 连接（模型探测、API 调用尤其明显）。
fn cached_client(
    config: &ProxyConfig,
    target: &str,
    timeout_seconds: u64,
    kind: u8,
    builder: reqwest::blocking::ClientBuilder,
) -> Result<Client> {
    let key = ClientCacheKey {
        mode: match config.mode {
            ProxyMode::Direct => 0,
            ProxyMode::System => 1,
            ProxyMode::Custom => 2,
        },
        url: config.url.clone(),
        bypass: config.bypass.clone(),
        loopback: is_loopback(target),
        kind,
        timeout_seconds: timeout_seconds.max(5),
    };
    if let Some(hit) = CLIENTS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return Ok(hit);
    }
    let client = build_with(config, target, builder)?;
    let mut cache = CLIENTS.write().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= MAX_CACHED_CLIENTS && !cache.contains_key(&key) {
        cache.clear();
    }
    cache.insert(key, client.clone());
    Ok(client)
}

fn build_with(
    config: &ProxyConfig,
    target: &str,
    builder: reqwest::blocking::ClientBuilder,
) -> Result<Client> {
    let builder = if is_loopback(target) {
        builder.no_proxy()
    } else {
        match config.mode {
            ProxyMode::Direct => builder.no_proxy(),
            // reqwest 默认就读环境变量与系统代理。
            ProxyMode::System => builder,
            ProxyMode::Custom => {
                let url = parse_proxy_url(&config.url)?;
                let proxy = Proxy::all(url)
                    .context("代理地址无效")?
                    .no_proxy(NoProxy::from_string(&config.bypass));
                builder.proxy(proxy)
            }
        }
    };
    builder.build().context("创建 HTTP 客户端失败")
}

/// 校验并规整代理地址。没写协议的按 `http://` 补上——多数代理软件界面上
/// 只显示 `127.0.0.1:7890`，照抄过来就该能用。
pub fn parse_proxy_url(raw: &str) -> Result<Url> {
    let raw = raw.trim();
    if raw.is_empty() {
        bail!("已选「自定义代理」，但没有填写代理地址");
    }
    let text = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let url = Url::parse(&text).with_context(|| format!("代理地址无法识别：{raw}"))?;
    if !SCHEMES.contains(&url.scheme()) {
        bail!(
            "不支持的代理协议 {}，可用：{}",
            url.scheme(),
            SCHEMES.join(" / ")
        );
    }
    if url.host_str().is_none_or(str::is_empty) {
        bail!("代理地址缺少主机名：{raw}");
    }
    Ok(url)
}

/// 目标是不是本机。解析不了的地址当作非本机，交给后面的请求去报错。
fn is_loopback(target: &str) -> bool {
    let Ok(url) = Url::parse(target.trim()) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip.is_loopback();
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom(url: &str) -> ProxyConfig {
        ProxyConfig {
            mode: ProxyMode::Custom,
            url: url.into(),
            bypass: String::new(),
        }
    }

    /// 自定义代理：大小写两套都下发，Node 靠小写变量名认代理。
    #[test]
    fn custom_proxy_env_sets_both_cases_and_node_flag() {
        let env = proxy_env_from(
            ProxyMode::Custom,
            "http://127.0.0.1:7890",
            "intranet.gov.cn",
            |_| None,
        );
        let get = |name: &str| {
            env.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(get("HTTP_PROXY"), Some("http://127.0.0.1:7890"));
        assert_eq!(get("HTTPS_PROXY"), Some("http://127.0.0.1:7890"));
        assert_eq!(get("ALL_PROXY"), Some("http://127.0.0.1:7890"));
        assert_eq!(get("NO_PROXY"), Some("intranet.gov.cn"));
        assert_eq!(get("http_proxy"), Some("http://127.0.0.1:7890"));
        assert_eq!(get("https_proxy"), Some("http://127.0.0.1:7890"));
        assert_eq!(get("all_proxy"), Some("http://127.0.0.1:7890"));
        assert_eq!(get("no_proxy"), Some("intranet.gov.cn"));
        assert_eq!(get("NODE_USE_ENV_PROXY"), Some("1"));
        // 空地址 / 空绕过不传，免得 host 拿到空代理变量。
        let env = proxy_env_from(ProxyMode::Custom, "", "", |_| None);
        assert!(
            env.iter().all(|(key, _)| key == "NODE_USE_ENV_PROXY"),
            "{env:?}"
        );
    }

    /// 直连：只写死绕过，不转发任何代理变量。
    #[test]
    fn direct_proxy_env_forces_no_proxy() {
        let env = proxy_env_from(ProxyMode::Direct, "http://ignored:1", "", |_| {
            Some("http://system-proxy:3128".into())
        });
        assert_eq!(
            env,
            vec![
                ("NO_PROXY".to_string(), "*".to_string()),
                ("no_proxy".to_string(), "*".to_string()),
            ]
        );
    }

    /// 跟随系统：当前进程环境里有的代理变量原样转发，大小写两种都带上。
    #[test]
    fn system_proxy_env_forwards_the_process_environment() {
        let env = proxy_env_from(ProxyMode::System, "", "", |name| match name {
            "HTTPS_PROXY" | "https_proxy" => Some("http://system-proxy:3128".into()),
            "NO_PROXY" | "no_proxy" => Some("localhost,10.0.0.0/8".into()),
            _ => None,
        });
        let get = |name: &str| {
            env.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(get("HTTPS_PROXY"), Some("http://system-proxy:3128"));
        assert_eq!(get("https_proxy"), Some("http://system-proxy:3128"));
        assert_eq!(get("NO_PROXY"), Some("localhost,10.0.0.0/8"));
        assert_eq!(get("no_proxy"), Some("localhost,10.0.0.0/8"));
        assert_eq!(get("HTTP_PROXY"), None, "没设的变量不能凭空造一个");
        assert!(env.iter().all(|(_, value)| !value.is_empty()));
    }

    #[test]
    fn loopback_targets_are_recognised() {
        assert!(is_loopback("http://127.0.0.1:1234/v1"));
        assert!(is_loopback("http://127.8.9.10/v1"));
        assert!(is_loopback("http://localhost:11434/v1"));
        assert!(is_loopback("http://LOCALHOST./v1"));
        assert!(is_loopback("http://[::1]:1234/v1"));
        assert!(!is_loopback("https://api.deepseek.com/v1"));
        assert!(!is_loopback("http://192.168.1.10:1234/v1"));
        assert!(!is_loopback("not a url"));
    }

    #[test]
    fn proxy_url_without_scheme_defaults_to_http() {
        let url = parse_proxy_url(" 127.0.0.1:7890 ").unwrap();
        assert_eq!(url.as_str(), "http://127.0.0.1:7890/");
        let url = parse_proxy_url("localhost:7890").unwrap();
        assert_eq!(url.scheme(), "http");
    }

    #[test]
    fn proxy_url_accepts_socks_with_credentials() {
        let url = parse_proxy_url("socks5h://user:pa%40ss@10.0.0.2:1080").unwrap();
        assert_eq!(url.scheme(), "socks5h");
        assert_eq!(url.username(), "user");
    }

    #[test]
    fn proxy_url_rejects_bad_input() {
        assert!(parse_proxy_url("").is_err());
        assert!(parse_proxy_url("ftp://10.0.0.2:21").is_err());
        assert!(parse_proxy_url("http://").is_err());
    }

    #[test]
    fn custom_mode_builds_for_every_scheme() {
        for scheme in SCHEMES {
            let config = custom(&format!("{scheme}://127.0.0.1:1080"));
            assert!(
                client_with_proxy(&config, "https://api.example.com/v1", 30).is_ok(),
                "{scheme}"
            );
        }
    }

    #[test]
    fn clients_are_cached_per_proxy_loopback_kind_and_timeout() {
        // 用本测试专属的代理端口作 key 标记，不清理全局表，避免与并行用例互相干扰。
        let tag = "http://127.0.0.1:57991";
        let proxy_cfg = custom(tag);
        let matching = |cache: &std::collections::HashMap<ClientCacheKey, Client>| {
            cache
                .keys()
                .filter(|k| k.url == tag && k.mode == 2)
                .cloned()
                .collect::<Vec<_>>()
        };
        let _a = client_with_proxy(&proxy_cfg, "http://127.0.0.1:11434/v1", 30).unwrap();
        let _b = client_with_proxy(&proxy_cfg, "http://127.0.0.1:1234/v1", 30).unwrap();
        assert_eq!(matching(&CLIENTS.read().unwrap()).len(), 1);
        let _c = client_with_proxy(&proxy_cfg, "http://192.168.1.20:11434/v1", 30).unwrap();
        assert_eq!(matching(&CLIENTS.read().unwrap()).len(), 2);
    }

    #[test]
    fn custom_mode_without_url_fails_instead_of_going_direct() {
        let err = client_with_proxy(&custom(""), "https://api.example.com/v1", 30).unwrap_err();
        assert!(format!("{err:#}").contains("没有填写代理地址"));
    }

    #[test]
    fn loopback_target_ignores_broken_custom_proxy() {
        assert!(client_with_proxy(&custom(""), "http://127.0.0.1:1234/v1", 30).is_ok());
    }

    /// 起一个只接一次连接的本机服务，把收到的头几个字节交回来，再答一个
    /// 固定的响应。
    fn one_shot_server(
        respond: impl FnOnce(&mut std::net::TcpStream) -> Vec<u8> + Send + 'static,
    ) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            respond(&mut stream)
        });
        (port, handle)
    }

    const OK: &[u8] = b"HTTP/1.1 200 OK
Content-Length: 11
Connection: close

{\"data\":[]}";

    #[test]
    fn http_proxy_receives_the_request() {
        use std::io::{Read, Write};
        let (port, handle) = one_shot_server(|stream| {
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap();
            stream.write_all(OK).unwrap();
            buf[..n].to_vec()
        });
        let client = client_with_proxy(
            &custom(&format!("127.0.0.1:{port}")),
            "http://model.example.invalid/v1",
            10,
        )
        .unwrap();
        let body = client
            .get("http://model.example.invalid/v1/models")
            .send()
            .unwrap()
            .text()
            .unwrap();
        assert_eq!(body, "{\"data\":[]}");
        let seen = String::from_utf8(handle.join().unwrap()).unwrap();
        assert!(
            seen.starts_with("GET http://model.example.invalid/v1/models HTTP/1.1"),
            "{seen}"
        );
    }

    #[test]
    fn socks5h_proxy_receives_the_hostname() {
        use std::io::{Read, Write};
        let (port, handle) = one_shot_server(|stream| {
            // 问候：VER NMETHODS METHODS…，答「无需认证」。
            let mut head = [0u8; 2];
            stream.read_exact(&mut head).unwrap();
            let mut methods = vec![0u8; head[1] as usize];
            stream.read_exact(&mut methods).unwrap();
            stream.write_all(&[5, 0]).unwrap();
            // CONNECT：VER CMD RSV ATYP=3(域名) LEN 域名 PORT。
            let mut req = [0u8; 5];
            stream.read_exact(&mut req).unwrap();
            assert_eq!(&req[..4], &[5, 1, 0, 3]);
            let mut host = vec![0u8; req[4] as usize];
            stream.read_exact(&mut host).unwrap();
            let mut target_port = [0u8; 2];
            stream.read_exact(&mut target_port).unwrap();
            stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
            // 隧道打通后就是原样的 HTTP。
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).unwrap();
            stream.write_all(OK).unwrap();
            host
        });
        let client = client_with_proxy(
            &custom(&format!("socks5h://127.0.0.1:{port}")),
            "http://model.example.invalid/v1",
            10,
        )
        .unwrap();
        let status = client
            .get("http://model.example.invalid/v1/models")
            .send()
            .unwrap()
            .status();
        assert!(status.is_success());
        assert_eq!(handle.join().unwrap(), b"model.example.invalid");
    }

    #[test]
    fn bypass_list_goes_direct() {
        use std::io::{Read, Write};
        // 目标本身就是这个服务：绕过代理才连得上，走了代理（一个没人听的端口）就会失败。
        let (port, handle) = one_shot_server(|stream| {
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap();
            stream.write_all(OK).unwrap();
            buf[..n].to_vec()
        });
        let config = ProxyConfig {
            mode: ProxyMode::Custom,
            url: "http://192.0.2.1:9".into(),
            bypass: "127.0.0.0/8".into(),
        };
        // 用网段 IP 而不是 127.0.0.1 的字面判断：走的是 bypass 规则，不是本机直连。
        let target = format!("http://127.0.0.1:{port}/v1");
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .proxy(
                Proxy::all(parse_proxy_url(&config.url).unwrap())
                    .unwrap()
                    .no_proxy(NoProxy::from_string(&config.bypass)),
            )
            .build()
            .unwrap();
        client.get(format!("{target}/models")).send().unwrap();
        let seen = String::from_utf8(handle.join().unwrap()).unwrap();
        assert!(seen.starts_with("GET /v1/models HTTP/1.1"), "{seen}");
    }
}
