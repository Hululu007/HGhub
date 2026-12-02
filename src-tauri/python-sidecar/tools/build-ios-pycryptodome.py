#!/usr/bin/env python3
"""在 macOS 上用 BeeWare xbuild 把 pycryptodome 交叉编译成 arm64 iOS wheel，
解进 gen/apple/app_packages/Crypto/，再由 sync-ios-python.mjs 的
--install-app 按 .so→Framework 流程装进 .app。

为什么不在 requirements.txt 的纯 Python 流程里打：
pycryptodome 含 C 扩展，桌面 wheel 的 .so 不能拷进 iOS 包；必须针对
BeeWare Python-Apple-support 3.12-b13（CPython 3.12.16，arm64 iOS）
重新编译。xbuild（BeeWare 的 PEP 517 交叉编译前端）用 xcframework
自带的 sysconfigdata 配好交叉环境，编出的 wheel 里是 .abi3.so。

只打 AES-CBC 链需要的三个 .so（其余子模块缺失时 spider_runner 的
Cryptodome 兼容层直接跳过，不会炸边车）：
- Crypto/Cipher/_raw_aes.abi3.so（AES 本体）
- Crypto/Cipher/_raw_cbc.abi3.so（3.23.0 的 CBC 模式在 import 时必加载）
- Crypto/Util/_cpuid_c.abi3.so（_cpu_features 在 import AES 时必加载；
  arm64 上 have_aes_ni() 为假，_raw_aesni 不加载）
其余 .so 不打：_raw_aesni 只要 x86 AES-NI；_strxor 在 3.23.0 的 CBC
路径上没用到；Hash/PublicKey 等子模块缺 .so 时报 OSError，由兼容层跳过。
以后要加别的子模块，在 MINIMAL_SO 里加一行对应 .so 即可。

运行位置：在 build-ios-unsigned.sh 里，sync-ios-python.mjs（准备步骤，
下载 xcframework）之后、--install-app 之前。没有 xcframework 时跳过
（exit 0，和其它 sync 脚本同一约定）；一旦决定编译，下载/编译失败
即报错退出，不静默出一个缺 Crypto 的包。

用法：
    python3 tools/build-ios-pycryptodome.py [--xcframework DIR] [--out DIR]
"""
import hashlib
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

# 与 requirements.txt 里放开的 pin 同一版本；改版时两边一起改。
REQUIREMENTS = Path(__file__).resolve().parent.parent / "requirements.txt"
# pycryptodome 3.23.0 sdist（PyPI 文件不可变）的 sha256，下载后校验。
SDIST_SHA256 = "447700a657182d60338bab09fdb27518f8856aecd80ae4c6bdddb67ff5da44ef"
XBUILD_VERSION = "0.5.0"

# AES-CBC 链需要的 .so（wheel 内的相对路径）。见模块 docstring。
MINIMAL_SO = [
    "Crypto/Cipher/_raw_aes.abi3.so",
    "Crypto/Cipher/_raw_cbc.abi3.so",
    "Crypto/Util/_cpuid_c.abi3.so",
]

# Mach-O 64 位魔数（小端）与 arm64 cputype，用于校验编出的 .so 真是 arm64 iOS。
MACHO_MAGIC_64 = 0xFEEDFACF
CPU_TYPE_ARM64 = 0x0100000C


def log(msg):
    print(f"[pycryptodome] {msg}", flush=True)


def read_pin():
    for line in REQUIREMENTS.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line.startswith("pycryptodome=="):
            return line.split("==", 1)[1].strip()
    raise SystemExit("requirements.txt 里没有放开的 pycryptodome==x.y.z pin")


def run(cmd, **kw):
    log("$ " + " ".join(str(c) for c in cmd))
    subprocess.run(cmd, check=True, **kw)


def check_arm64_macho(path):
    with open(path, "rb") as f:
        magic, cputype = struct.unpack("<II", f.read(8))
    if magic != MACHO_MAGIC_64 or cputype != CPU_TYPE_ARM64:
        raise SystemExit(f"{path} 不是 arm64 Mach-O（magic={magic:#x} cputype={cputype:#x}）")


def find_python312():
    # xbuild 要求 venv 的 Python 版本与 sysconfig 一致：xcframework 是
    # Python-Apple-support 3.12-b13，venv 必须用 Python 3.12 建。
    # runner 默认的 python3 可能是 3.15（xbuild 会报
    # "target venv is Python 3.15.2; build details file is for Python 3.12"），
    # 所以这里显式找 3.12；找不到就报错退出，不静默回落到默认版本。
    candidates = []
    found = shutil.which("python3.12")
    if found:
        candidates.append(Path(found))
    for base in ("/opt/homebrew/opt/python@3.12/bin/python3.12",
                 "/usr/local/opt/python@3.12/bin/python3.12"):
        candidates.append(Path(base))
    # GitHub runner 的 hostedtoolcache（setup-python 装的版本）。
    candidates += sorted(Path("/opt/hostedtoolcache/Python").glob("3.12.*/arm64/bin/python"))
    for cand in candidates:
        if not cand.is_file():
            continue
        try:
            out = subprocess.run([str(cand), "--version"], capture_output=True,
                                 text=True, timeout=30).stdout.strip()
        except Exception:
            continue
        if out.startswith("Python 3.12."):
            log(f"建 venv 用 {cand}（{out}）")
            return cand
    raise SystemExit(
        "找不到 Python 3.12：xbuild 要求 venv 与 sysconfig 同为 3.12，"
        "请先 brew install python@3.12（或在 CI 里加 actions/setup-python 3.12）"
    )


def main():
    import argparse

    here = Path(__file__).resolve()
    repo = here.parent.parent.parent.parent
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--xcframework",
        default=repo / "src-tauri" / "gen" / "apple" / "Python.xcframework",
        type=Path,
    )
    parser.add_argument(
        "--out",
        default=repo / "src-tauri" / "gen" / "apple" / "app_packages",
        type=Path,
    )
    args = parser.parse_args()

    if sys.platform != "darwin":
        log("跳过：只在 macOS 上交叉编译（本机是 %s）" % sys.platform)
        return 0
    sysconfig = (
        args.xcframework
        / "ios-arm64"
        / "platform-config"
        / "arm64-iphoneos"
        / "_sysconfigdata__ios_arm64-iphoneos.py"
    )
    if not sysconfig.is_file():
        log("跳过：找不到 %s（先跑 node scripts/sync-ios-python.mjs 准备步骤）" % sysconfig)
        return 0

    version = read_pin()
    log(f"目标：pycryptodome {version} → arm64 iOS（sysconfig：{sysconfig}）")

    with tempfile.TemporaryDirectory(prefix="pycryptodome-ios-") as tmp:
        tmp = Path(tmp)
        # 1. 下载 sdist 并校验 sha256。
        run(
            [sys.executable, "-m", "pip", "download", "--no-deps", "--no-binary", ":all:",
             f"pycryptodome=={version}", "-d", str(tmp / "sdist")],
            stdout=subprocess.DEVNULL,
        )
        sdists = sorted((tmp / "sdist").glob("*.tar.gz"))
        if len(sdists) != 1:
            raise SystemExit(f"sdist 下载异常：{sdists}")
        digest = hashlib.sha256(sdists[0].read_bytes()).hexdigest()
        if digest != SDIST_SHA256:
            raise SystemExit(f"sdist sha256 不符：期望 {SDIST_SHA256}，实际 {digest}")
        log(f"sdist 已校验（{sdists[0].name}）")

        # 2. 解包 sdist，建 xbuild 专用 venv（必须用 Python 3.12，与 sysconfig 一致）。
        sdist_dir = tmp / "src"
        sdist_dir.mkdir()
        run(["tar", "-xzf", str(sdists[0]), "-C", str(sdist_dir)])
        (sdist_root,) = [p for p in sdist_dir.iterdir() if p.is_dir()]
        venv_python312 = find_python312()
        venv = tmp / "venv"
        run([str(venv_python312), "-m", "venv", str(venv)])
        venv_python = venv / "bin" / "python"
        venv_version = subprocess.run(
            [str(venv_python), "--version"], capture_output=True, text=True
        ).stdout.strip()
        if not venv_version.startswith("Python 3.12."):
            raise SystemExit(f"venv Python 版本不对：{venv_version}（应为 3.12.x）")
        run(
            [str(venv_python), "-m", "pip", "install", "-q", f"xbuild=={XBUILD_VERSION}"],
            stdout=subprocess.DEVNULL,
        )

        # 3. 交叉编译 wheel（--sysconfig 钉住 3.12-b13 的 sysconfigdata，
        # 不让 xbuild 自己下载别的版本支持包）。
        wheel_dir = tmp / "wheel"
        wheel_dir.mkdir()
        run(
            [str(venv_python), "-m", "xbuild", "--sysconfig", str(sysconfig),
             str(sdist_root), "-o", str(wheel_dir)],
        )
        wheels = sorted(wheel_dir.glob("*.whl"))
        if len(wheels) != 1:
            raise SystemExit(f"wheel 产物异常：{wheels}")
        log(f"wheel 已编出（{wheels[0].name}）")

        # 4. 解 wheel：全部 Crypto .py + 最小 .so 集，写进 gen/apple/app_packages/Crypto/。
        dest = args.out / "Crypto"
        shutil.rmtree(dest, ignore_errors=True)
        dest.mkdir(parents=True)
        copied_py = copied_so = 0
        with zipfile.ZipFile(wheels[0]) as zf:
            for member in zf.namelist():
                if member.endswith("/"):
                    continue
                path = Path(member)
                if path.parts[0] != "Crypto":
                    continue
                if path.suffix == ".py":
                    target = dest / Path(*path.parts[1:])
                    target.parent.mkdir(parents=True, exist_ok=True)
                    with zf.open(member) as src, open(target, "wb") as dst:
                        shutil.copyfileobj(src, dst)
                    copied_py += 1
                elif member in MINIMAL_SO:
                    target = dest / Path(*path.parts[1:])
                    target.parent.mkdir(parents=True, exist_ok=True)
                    with zf.open(member) as src, open(target, "wb") as dst:
                        shutil.copyfileobj(src, dst)
                    check_arm64_macho(target)
                    copied_so += 1
            # dist-info 只留 METADATA 与 LICENSE（署名与版本备查，与纯 Python 包同例）。
            for member in zf.namelist():
                path = Path(member)
                if ".dist-info/" in member and path.name in {"METADATA", "LICENSE", "LICENSE.txt"}:
                    target = args.out / path.parts[0] / path.name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    with zf.open(member) as src, open(target, "wb") as dst:
                        shutil.copyfileobj(src, dst)
        if copied_so != len(MINIMAL_SO):
            missing = [s for s in MINIMAL_SO if not (dest / Path(*Path(s).parts[1:])).exists()]
            raise SystemExit(f"wheel 里缺最小 .so 集：{missing}")
        log(f"已写进 {dest}：{copied_py} 个 .py + {copied_so} 个 arm64 .so")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
