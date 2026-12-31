"""Build the optional kit and exercise native clients against isolated SDK ports."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]


def run(*args, **extra):
    subprocess.run(args, cwd=ROOT, check=True, env={**os.environ, **extra})


def integration_test(test, **env):
    result = subprocess.run(
        ["cargo", "test", "--locked", "--offline", "-p", "unsynapsed-engine",
         "--lib", test, "--", "--ignored", "--exact"],
        cwd=ROOT, env={**os.environ, **env}, stdout=subprocess.PIPE, text=True)
    print(result.stdout, flush=True)
    result.check_returncode()
    if "test result: ok. 1 passed;" not in result.stdout:
        raise RuntimeError(f"Missing integration test {test}")


def check(build, arch, stage):
    options = ["-DCMAKE_BUILD_TYPE=Release", "-DBUILD_TESTING=ON"]
    exe = build / "chroma-test-client"
    if sys.platform == "win32":
        options += ["-A", arch]
        exe = build / "Release" / "chroma-test-client.exe"
    elif sys.platform == "darwin":
        # Both slices use std::binary_semaphore, available since macOS 11.
        # Keep the minimum independent of the macOS version running CI.
        options += ["-DCMAKE_OSX_ARCHITECTURES=arm64;x86_64",
                    "-DCMAKE_OSX_DEPLOYMENT_TARGET=11.0"]
    run("cmake", "-S", "integrations/chroma", "-B", build, *options)
    run("cmake", "--build", build, "--config", "Release", "--parallel", "3")
    run("ctest", "--test-dir", build, "-C", "Release", "--output-on-failure")
    integration_test("chroma::tests::native_bridge_end_to_end",
                     UNSYNAPSED_TEST_CHROMA_CLIENT=str(exe.resolve(strict=True)))
    if stage:
        run("cmake", "--install", build, "--config", "Release", "--prefix", stage)
        if sys.platform == "darwin":
            library = stage / "libUnSynapsedChroma.dylib"
            # Apple's lipo treats every argument after -verify_arch as a CPU.
            run("lipo", library, "-verify_arch", "x86_64", "arm64")
            run("codesign", "--force", "--sign", "-", "--timestamp=none", library)
            run("codesign", "--verify", "--all-architectures", library)
        elif sys.platform == "win32":
            library = stage / ("UnSynapsedChroma64.dll" if arch == "x64" else "UnSynapsedChroma.dll")
        else:
            library = stage / "libUnSynapsedChroma.so"
        for source in ["UnSynapsedChroma.h", "UnSynapsedChromaLoader.h", "probe.cpp", "sample.cpp"]:
            if not (stage / source).is_file():
                raise RuntimeError(f"Missing native client source {source}")
        # Validate the installed release artifact independently of the
        # test-only library. Neither command opens a session on port 54235.
        probe = exe.with_name("chroma-probe" + exe.suffix)
        run(probe, library)
        run(exe, "--exports", library)


def secure_test(root):
    # Use a private, temporary certificate. The openssl.cnf format works
    # with the system LibreSSL on macOS as well as OpenSSL.
    openssl = shutil.which("openssl")
    if not openssl and sys.platform == "win32":
        bundled = Path(os.environ.get("ProgramFiles", "C:/Program Files")) / "Git/usr/bin/openssl.exe"
        if bundled.is_file():
            openssl = str(bundled)
    if not openssl:
        raise RuntimeError("OpenSSL or LibreSSL is required to test local HTTPS and WSS")
    config = root / "openssl.cnf"
    config.write_text(
        "[req]\nprompt=no\ndistinguished_name=subject\nx509_extensions=server\n"
        "[subject]\nCN=localhost\n[server]\nsubjectAltName=DNS:localhost\n"
        "basicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n",
        encoding="ascii",
    )
    run(openssl, "req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes",
        "-days", "1", "-sha256", "-config", config,
        "-keyout", root / "key.pem", "-out", root / "cert.pem")
    integration_test(
        "chroma::server::secure::secure_game_lighting_with_an_explicit_browser_origin",
        UNSYNAPSED_TEST_CHROMA_TLS_DIR=str(root))


WINDOWS_INDEX = """# Optional native Chroma kit for Windows

Choose the architecture of the program using the library.

- [64-bit client](x64/README.md)
- [32-bit client](Win32/README.md)

Each folder includes a library, the C header, a C++20 loader, two examples and the license.
Games compatible with local REST only need the running app.
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stage", type=Path, help="new directory for release kit files")
    args = parser.parse_args()
    run(sys.executable, "-B", "-s", "integrations/lighting/test_partner.py")
    integration_test("chroma::partner::tests::python_companion",
                     UNSYNAPSED_TEST_PARTNER_PY=str(Path(sys.executable).absolute()))
    stage = args.stage.resolve() if args.stage else None
    if stage:
        stage.mkdir(parents=True)
    # MSBuild expects intermediates outside %TEMP%. Keep the short-lived
    # native builds alongside Cargo's artifacts, separate from the TLS key.
    builds = None
    if sys.platform == "win32":
        builds = ROOT / os.environ.get("CARGO_TARGET_DIR", "target")
        builds.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="chroma-", dir=builds) as scratch:
        root = Path(scratch)
        if sys.platform == "win32":
            for arch in ("x64", "Win32"):
                check(root / arch, arch, stage / arch if stage else None)
            if stage:
                for arch in ("x64", "Win32"):
                    guide = stage / arch / "README.md"
                    if not guide.is_file():
                        raise SystemExit(f"Missing {arch} kit instructions")
                    # The Windows kit adds an architecture directory inside integrations/chroma.
                    contents = guide.read_text(encoding="utf-8")
                    guide.write_text(contents.replace("](../../docs/", "](../../../docs/"),
                                     encoding="utf-8", newline="\n")
                (stage / "README.md").write_text(WINDOWS_INDEX, encoding="utf-8", newline="\n")
        else:
            check(root / "native", None, stage)
    with tempfile.TemporaryDirectory(prefix="chroma-tls-") as certificates:
        secure_test(Path(certificates))


if __name__ == "__main__":
    main()
