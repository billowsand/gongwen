#!/usr/bin/env python3
"""界面 / 文稿成品视觉验收：把图片交给视觉模型，强制返回 PASS / FAIL。

用法示例：

    python3 scripts/vision-verify.py \
        --image tmp/visual-verify/phone-record/pdf-page1.png \
        --image tmp/visual-verify/phone-record/preview.png \
        --requirement "电话记录单要素标签和值都居中；单位两行不压线；行距与预览一致" \
        --out tmp/visual-verify/phone-record/verdict.json

密钥只从环境变量或本机 gitignore 的 `model_api_test.md.txt` 读取，绝不写进仓库文件。
需要配置：视觉模型名（`GONGWEN_VISION_MODEL` 或 `--model`）、接口密钥与地址
（`GONGWEN_VISION_API_KEY` / `GONGWEN_VISION_BASE_URL`，或 `--provider` + 对应提供商密钥）。
退出码：0 = PASS，2 = FAIL，3 = 接口失败或无法判定（都不得当作通过）。
"""

from __future__ import annotations

import argparse
import base64
import json
import mimetypes
import os
import re
import sys
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_KEYS_FILE = ROOT / "model_api_test.md.txt"

PROVIDERS: dict[str, dict[str, object]] = {
    "qny": {"base": "https://api.qnaigc.com", "env": ["QNY_API_KEY", "QNAIGC_API_KEY"]},
    "dmxapi": {"base": "https://www.dmxapi.cn", "env": ["DMXAPI_API_KEY"]},
    "siliconflow": {"base": "https://api.siliconflow.cn", "env": ["SILICONFLOW_API_KEY"]},
}

URL_PROVIDER_HINTS = [
    ("qnaigc", "qny"),
    ("dmxapi", "dmxapi"),
    ("siliconflow", "siliconflow"),
]

SYSTEM_PROMPT = """你是严格的界面与文档版面视觉验收员。
你只依据用户提供的渲染图片做判断，不猜测源码、测试或未展示的效果。
必须逐项检查：文字是否重叠、压线、裁切或溢出色块/单元格/页面；对齐与居中；行距与换行；
留白与边距；字体字号、颜色、可见性；多张图之间是否一致。
第一行必须严格输出 `VERDICT: PASS` 或 `VERDICT: FAIL`，然后在后面逐项列出依据；
只要发现任何重叠、压线、裁切、错位或未满足验收要求的问题，就必须判 FAIL。"""


def normalize_base(url: str) -> str:
    base = url.strip().rstrip("/")
    if base.endswith("/v1"):
        base = base[: -len("/v1")]
    return base


def provider_from_url(url: str) -> str | None:
    low = url.lower()
    for hint, provider in URL_PROVIDER_HINTS:
        if hint in low:
            return provider
    return None


def load_keys(keys_file: Path) -> dict[str, dict[str, str]]:
    """从本机密钥文件读取 `url: 地址` + 下一行密钥的分组。"""
    credentials: dict[str, dict[str, str]] = {}
    if not keys_file.is_file():
        return credentials
    lines = keys_file.read_text(encoding="utf-8-sig").splitlines()
    index = 0
    pending: str | None = None
    while index < len(lines):
        line = lines[index].strip()
        index += 1
        if not line or line.startswith("#"):
            continue
        low = line.lower()
        if low in PROVIDERS:
            pending = low
            continue
        url = None
        if low.startswith("url:"):
            url = line[4:].strip()
        elif low.startswith("http://") or low.startswith("https://"):
            url = line
        if url is None:
            pending = None
            continue
        while index < len(lines) and not lines[index].strip():
            index += 1
        if index >= len(lines):
            break
        key = lines[index].strip()
        index += 1
        provider = provider_from_url(url) or pending
        if provider and provider in PROVIDERS:
            credentials[provider] = {
                "base": normalize_base(url),
                "key": key,
            }
        pending = None
    return credentials


def resolve(args: argparse.Namespace) -> tuple[str, str, str]:
    keys = load_keys(Path(args.keys_file))
    provider = args.provider
    if provider is None:
        for candidate in (args.base_url, os.environ.get("GONGWEN_VISION_BASE_URL")):
            if candidate:
                provider = provider_from_url(candidate)
                break
    if provider is None and len(keys) == 1:
        provider = next(iter(keys))

    base = args.base_url or os.environ.get("GONGWEN_VISION_BASE_URL")
    key = args.api_key or os.environ.get("GONGWEN_VISION_API_KEY")
    if provider:
        preset = PROVIDERS.get(provider)
        if not base and provider in keys:
            base = keys[provider]["base"]
        if not key and provider in keys:
            key = keys[provider]["key"]
        if not base and preset:
            base = str(preset["base"])
        if not key and preset:
            for env_name in preset["env"]:  # type: ignore[union-attr]
                key = os.environ.get(env_name)
                if key:
                    break
    if not key and args.base_url:
        # 自定义地址（例如本机视觉模型）：允许只配 GONGWEN_VISION_API_KEY 或 --api-key。
        key = os.environ.get("GONGWEN_VISION_API_KEY")
    model = args.model or os.environ.get("GONGWEN_VISION_MODEL")
    if not key and base and any(
        host in base for host in ("127.0.0.1", "localhost", "0.0.0.0", "::1")
    ):
        key = "local"

    missing = []
    if not base:
        missing.append("接口地址（--base-url 或 GONGWEN_VISION_BASE_URL，或 --provider）")
    if not key:
        missing.append(
            "密钥（--api-key、GONGWEN_VISION_API_KEY、对应提供商环境变量或 model_api_test.md.txt）"
        )
    if not model:
        missing.append("视觉模型名（--model 或 GONGWEN_VISION_MODEL）")
    if missing:
        sys.stderr.write("视觉验收无法执行，缺少：" + "；".join(missing) + "\n")
        sys.exit(3)
    return normalize_base(base), key.strip(), model.strip()


def image_part(path: Path) -> dict:
    if not path.is_file():
        sys.stderr.write(f"图片不存在：{path}\n")
        sys.exit(3)
    mime = mimetypes.guess_type(path.name)[0] or "image/png"
    data = base64.b64encode(path.read_bytes()).decode("ascii")
    return {"type": "image_url", "image_url": {"url": f"data:{mime};base64,{data}"}}


def call_vision(base: str, key: str, model: str, content: list[dict], timeout: float) -> dict:
    url = f"{base}/v1/chat/completions"
    payload = {
        "model": model,
        "temperature": 0,
        "max_tokens": 2000,
        "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
            {"role": "user", "content": content},
        ],
    }
    request = urllib.request.Request(
        url,
        data=json.dumps(payload, ensure_ascii=False).encode("utf-8"),
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json",
            "Authorization": f"Bearer {key}",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return json.loads(response.read().decode("utf-8"))
    except urllib.error.HTTPError as error:
        body = error.read().decode("utf-8", "replace")
        sys.stderr.write(f"视觉模型接口返回 HTTP {error.code}：{body[:800]}\n")
        sys.exit(3)
    except Exception as error:  # noqa: BLE001 - 网络/解析失败一律按验收未完成处理
        sys.stderr.write(f"视觉模型调用失败：{error}\n")
        sys.exit(3)


def message_text(response: dict) -> str:
    try:
        content = response["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError):
        sys.stderr.write(f"视觉模型响应格式异常：{json.dumps(response, ensure_ascii=False)[:800]}\n")
        sys.exit(3)
    if isinstance(content, list):
        parts = []
        for item in content:
            if isinstance(item, dict) and isinstance(item.get("text"), str):
                parts.append(item["text"])
            elif isinstance(item, str):
                parts.append(item)
        return "\n".join(parts)
    if not isinstance(content, str):
        sys.stderr.write("视觉模型没有返回文本内容。\n")
        sys.exit(3)
    return content.strip()


def verdict_of(text: str) -> str:
    match = re.search(r"(?im)^\s*(?:VERDICT|结论)\s*[:：]\s*(PASS|FAIL)\b", text)
    if match:
        return match.group(1).upper()
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        upper = line.upper()
        if "FAIL" in upper:
            return "FAIL"
        if "PASS" in upper:
            return "PASS"
        break
    return "UNKNOWN"


def main() -> int:
    parser = argparse.ArgumentParser(description="调用视觉模型验收界面/文稿成品图片")
    parser.add_argument(
        "--image",
        action="append",
        required=True,
        help="待验收图片路径，可重复传入（PNG/JPG/WebP）",
    )
    parser.add_argument("--requirement", required=True, help="验收要求/检查清单")
    parser.add_argument("--model", help="视觉模型名（可改用 GONGWEN_VISION_MODEL）")
    parser.add_argument("--provider", choices=sorted(PROVIDERS), help="提供商预设")
    parser.add_argument("--base-url", help="OpenAI 兼容接口地址（到域名即可）")
    parser.add_argument("--api-key", help="接口密钥")
    parser.add_argument(
        "--keys-file",
        default=str(DEFAULT_KEYS_FILE),
        help="本机密钥文件（默认 model_api_test.md.txt）",
    )
    parser.add_argument("--out", help="把裁决 JSON 写到该路径")
    parser.add_argument("--timeout", type=float, default=180.0, help="请求超时秒数")
    args = parser.parse_args()

    base, key, model = resolve(args)
    images = [Path(value) for value in args.image]
    content: list[dict] = [
        {
            "type": "text",
            "text": (
                f"验收要求：\n{args.requirement}\n\n"
                f"共 {len(images)} 张图片，按以下顺序提供：\n"
                + "\n".join(f"图{i + 1}：{path}" for i, path in enumerate(images))
                + "\n\n请逐项检查并按要求格式给出结论。"
            ),
        }
    ]
    for index, path in enumerate(images):
        content.append({"type": "text", "text": f"图{index + 1}：{path}"})
        content.append(image_part(path))

    response = call_vision(base, key, model, content, args.timeout)
    text = message_text(response)
    verdict = verdict_of(text)
    record = {
        "time": datetime.now(timezone.utc).isoformat(),
        "model": model,
        "base_url": base,
        "images": [str(path) for path in images],
        "requirement": args.requirement,
        "verdict": verdict,
        "response": text,
    }
    if args.out:
        out = Path(args.out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(record, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(text)
    print(f"\n视觉验收结论：{verdict}（模型：{model}）")
    if verdict == "PASS":
        return 0
    if verdict == "FAIL":
        return 2
    return 3


if __name__ == "__main__":
    raise SystemExit(main())
