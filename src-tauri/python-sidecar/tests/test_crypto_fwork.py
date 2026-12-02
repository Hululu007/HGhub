# pycryptodome .fwork 机制单元测试（本机 Linux 可跑，非 iOS）。
#
# 模拟 iOS 装包后的布局：gen/apple/app_packages/Crypto/ 里的两个 .so
# 被 sync-ios-python.mjs 的 installDylib 转成 Framework，原位置只留
# .fwork 占位文件；再验证 spider_runner 的 .fwork 解析补丁能让
# Crypto.Cipher.AES 照常 dlopen 并解密（小说源 upload.py 的解密路径）。
#
# 用法（需用装了 pycryptodome 的解释器跑，例如边车测试 venv）：
#     ~/workspace/tmp/pysidecar-test/venv/bin/python tests/test_crypto_fwork.py
# 本机没有 Crypto 时打印 SKIP 退出 0（测不了，不算失败）。
import importlib.util
import os
import shutil
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SIDECAR_DIR = os.path.dirname(HERE)

# 与 tools/build-ios-pycryptodome.py 的 MINIMAL_SO 同一套（AES-CBC 链）。
MINIMAL_SO = [
    "Crypto/Cipher/_raw_aes.abi3.so",
    "Crypto/Cipher/_raw_cbc.abi3.so",
    "Crypto/Util/_cpuid_c.abi3.so",
]

FAILURES = []


def check(name, cond, detail=""):
    print(("PASS " if cond else "FAIL ") + name + (f" — {detail}" if detail and not cond else ""))
    if not cond:
        FAILURES.append(name)


def convert_so_to_framework(app_dir, install_base, full_ext):
    """installDylib（scripts/sync-ios-python.mjs）的等价实现：.so 移进
    Framework，原位置留 .fwork 占位文件，framework 里留 .origin 回指。"""
    rel_ext = os.path.relpath(full_ext, app_dir).replace(os.sep, "/")
    python_ext = rel_ext[len(install_base) + 1:]
    full_module_name = python_ext.split(".")[0].replace("/", ".")
    framework_folder = f"Frameworks/{full_module_name}.framework"
    framework_dir = os.path.join(app_dir, framework_folder)
    os.makedirs(framework_dir, exist_ok=True)
    with open(os.path.join(framework_dir, "Info.plist"), "w", encoding="utf-8") as f:
        f.write('<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict></dict></plist>\n')
    fwork_path = full_ext[: -len(".so")] + ".fwork"
    with open(fwork_path, "w", encoding="utf-8") as f:
        f.write(f"{framework_folder}/{full_module_name}\n")
    with open(os.path.join(framework_dir, f"{full_module_name}.origin"), "w", encoding="utf-8") as f:
        f.write(f"{rel_ext[: -len('.so')]}.fwork\n")
    os.rename(full_ext, os.path.join(framework_dir, full_module_name))
    return full_module_name


def main():
    spec = importlib.util.find_spec("Crypto")
    if spec is None or not spec.submodule_search_locations:
        print("SKIP：本机解释器没有装 pycryptodome（用边车测试 venv 跑）")
        return 0
    real_crypto_dir = spec.submodule_search_locations[0]
    print(f"real Crypto: {real_crypto_dir}")

    with tempfile.TemporaryDirectory(prefix="fake-ios-app-") as tmp:
        app_dir = os.path.join(tmp, "Fake.app")
        app_packages = os.path.join(app_dir, "app_packages")
        fake_crypto = os.path.join(app_packages, "Crypto")
        # 1. 拷全部 .py（与 build-ios-pycryptodome.py 的解包规则一致）。
        shutil.copytree(
            real_crypto_dir,
            fake_crypto,
            ignore=shutil.ignore_patterns("*.so", "__pycache__", "*.pyc"),
        )
        # 2. 只拷最小 .so 集，再按 installDylib 转成 Framework。
        converted = []
        for rel in MINIMAL_SO:
            src = os.path.join(real_crypto_dir, os.path.relpath(rel, "Crypto"))
            dst = os.path.join(fake_crypto, os.path.relpath(rel, "Crypto"))
            os.makedirs(os.path.dirname(dst), exist_ok=True)
            shutil.copyfile(src, dst)
            converted.append(convert_so_to_framework(app_dir, "app_packages", dst))
        print(f"converted to frameworks: {converted}")
        check("fake layout: 3 frameworks", len(converted) == 3)
        check(
            "fake layout: .fwork placeholders",
            all(
                os.path.isfile(os.path.join(fake_crypto, os.path.relpath(r, "Crypto")[: -len(".so")] + ".fwork"))
                for r in MINIMAL_SO
            ),
        )
        check(
            "fake layout: no .so left in app_packages",
            not [p for p in _walk(app_packages) if p.endswith(".so")],
        )

        # 3. 假 app_packages 走在最前面，再 import 边车（触发 Crypto 兼容层）。
        sys.path.insert(0, app_packages)
        sys.path.insert(0, SIDECAR_DIR)
        import spider_runner  # noqa: E402

        import Crypto  # noqa: E402
        check("Crypto loads from fake app_packages", Crypto.__file__.startswith(app_packages), Crypto.__file__)

        # 4. AES-CBC 解密走 .fwork → Framework 二进制（ctypes 回退路径；
        # iOS 上没有 _cffi_backend，和这里一样）。
        from Crypto.Cipher import AES  # noqa: E402
        from Crypto.Util.Padding import pad, unpad  # noqa: E402

        key = b"242ccb8230d709e1"  # 小说源 upload.py 的 AES_KEY
        iv = bytes(range(16))
        plain = "“我没死？”柳无邪是被疼醒的。".encode("utf-8")
        ct = AES.new(key, AES.MODE_CBC, iv).encrypt(pad(plain, AES.block_size))
        pt = unpad(AES.new(key, AES.MODE_CBC, iv).decrypt(ct), AES.block_size)
        check("AES-CBC round-trip via .fwork", pt == plain)

        # 5. Cryptodome 别名：AES 注册了，缺 .so 的 MD5 被跳过且边车没炸。
        check("Cryptodome.Cipher.AES registered", "Cryptodome.Cipher.AES" in sys.modules)
        check("Cryptodome.Hash.MD5 skipped (no .so)", "Cryptodome.Hash.MD5" not in sys.modules)

        # 6. 解析函数本身：缺失的 .so 跟随 .fwork，现成的文件原样返回。
        from Crypto.Util._file_system import pycryptodome_filename  # noqa: E402

        resolved = pycryptodome_filename(["Crypto", "Cipher"], "_raw_aes.abi3.so")
        check(
            "resolver follows .fwork to framework binary",
            resolved.endswith("Frameworks/Crypto.Cipher._raw_aes.framework/Crypto.Cipher._raw_aes")
            and os.path.isfile(resolved),
            resolved,
        )

        # 7. 小说源的解密函数本身：用边车加载 upload.py，解密一段本地造的密文。
        novel_py = os.path.abspath(os.path.join(HERE, "..", "..", "..", "..", "user", "files", "upload.py"))
        if os.path.isfile(novel_py):
            import base64  # noqa: E402

            runner = spider_runner.SpiderRunner()
            code = open(novel_py, encoding="utf-8").read()
            lr = runner.load("novel", code)
            check("load upload.py via sidecar", lr.get("success") is True, str(lr)[:200])
            if lr.get("success"):
                instance = runner._spiders["novel"]["instance"]
                iv2 = bytes(range(16, 32))
                body = base64.b64encode(iv2 + AES.new(key, AES.MODE_CBC, iv2).encrypt(pad(plain, AES.block_size))).decode("ascii")
                got = instance.decrypt_content(body)
                check("upload.py decrypt_content via .fwork", got.encode("utf-8") == plain, got[:40])
        else:
            print(f"SKIP step 7：找不到 {novel_py}（用户文件，不在仓库里）")

    print()
    if FAILURES:
        print(f"{len(FAILURES)} FAILURES: {FAILURES}")
        return 1
    print("all checks passed")
    return 0


def _walk(root):
    for dirpath, _dirs, files in os.walk(root):
        for name in files:
            yield os.path.join(dirpath, name)


if __name__ == "__main__":
    raise SystemExit(main())
