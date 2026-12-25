#!/usr/bin/env python3
"""Exercise local Android staging without compiling Rust or running Gradle."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPTS = Path(__file__).resolve().parent
BASH = Path(os.environ.get("ProgramFiles", "")) / "Git/bin/bash.exe"


class AndroidDevTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        (self.root / "scripts").mkdir()
        (self.root / "bin").mkdir()

    def tool(self, name, body):
        path = self.root / "bin" / name
        path.write_bytes(("#!/bin/sh\nset -eu\n" + body + "\n").encode())
        path.chmod(0o755)

    def test_native_staging(self):
        script = "build-android-libraries.sh"
        shutil.copyfile(SCRIPTS / script, self.root / "scripts" / script)
        self.tool("cargo", 'case "$*" in *"--profile android-dev"*) ;; *) exit 2 ;; esac')
        self.tool("aarch64-linux-android26-clang",
                  'while [ "$1" != "-o" ]; do shift; done; echo launcher > "$2"')
        built = self.root / "target/aarch64-linux-android/android-dev/libflectar_mail_android.so"
        built.parent.mkdir(parents=True)
        staged = self.root / "jni" / built.name
        launcher = staged.with_name("libflectar_mail_entry.so")

        def run():
            subprocess.run([BASH if BASH.is_file() else "bash", "-c",
                            'unset CARGO_TARGET_DIR; export PATH="$PWD/bin:$PATH"; '
                            'bash scripts/build-android-libraries.sh bin jni --debug --single-look'],
                           cwd=self.root, check=True)

        built.write_bytes(b"one")
        run()
        self.assertTrue(staged.samefile(built))
        os.utime(launcher, (10000, 10000))
        run()
        self.assertEqual(launcher.stat().st_mtime, 10000)
        for replacement in (b"two", b"new"):
            # Replace Cargo's output without changing its size or timestamps.
            tmp = built.with_suffix(".tmp")
            tmp.write_bytes(replacement)
            shutil.copystat(built, tmp)
            tmp.replace(built)
            run()
            self.assertEqual(staged.read_bytes(), replacement)
            self.tool("ln", "exit 1")  # Model a cross-volume build directory.
        self.assertFalse(staged.samefile(built))
        self.tool("cp", 'echo partial > "$2"; exit 1')
        run()  # A matching fallback copy should remain untouched too.
        built.write_bytes(b"another build")
        with self.assertRaises(subprocess.CalledProcessError):
            run()
        self.assertEqual(staged.read_bytes(), b"new")
        self.assertFalse(list(staged.parent.glob(".native.*")))

    @unittest.skipUnless(os.name == "nt" and shutil.which("pwsh"), "Windows dev driver")
    def test_pdfium_cache(self):
        script = "build-android-dev.ps1"
        shutil.copyfile(SCRIPTS / script, self.root / "scripts" / script)
        gradle = self.root / "platform/android/gradle/gradlew.bat"
        gradle.parent.mkdir(parents=True)
        gradle.write_text("@exit /b 0\n")
        out = self.root / "target/android/dev/arm64-v8a"
        apk = out / "gradle/app/outputs/apk/debug/app-debug.apk"
        apk.parent.mkdir(parents=True)
        apk.touch()
        stage = self.root / "scripts/stage-pdfium.py"
        stage.write_text(
            "import pathlib, sys\n"
            "root = pathlib.Path(sys.argv[2])\n"
            "(root / 'pdfium-licenses').mkdir(parents=True, exist_ok=True)\n"
            "(root / 'pdfium-licenses/build.json').write_bytes(b'{}')\n"
            "(root / 'libpdfium.so').write_bytes(b'pdfium')\n"
            "with open('staged', 'a') as log: log.write('x')\n"
        )
        library = out / "gradle-jni/arm64-v8a/libpdfium.so"

        def run():
            subprocess.run(["pwsh", "-NoProfile", "-Command",
                            "function rustup { $global:LASTEXITCODE = 0 }; "
                            "& ./scripts/build-android-dev.ps1 | Out-Null"],
                           cwd=self.root, check=True)

        run()
        run()
        self.assertEqual((self.root / "staged").read_text(), "x")
        library.write_bytes(b"broken")
        run()
        self.assertEqual(library.read_bytes(), b"pdfium")
        stage.write_text(stage.read_text() + "# changed pin\n")
        run()
        self.assertEqual((self.root / "staged").read_text(), "xxx")


if __name__ == "__main__":
    unittest.main()
