"""Read-only 1Panel inbox -> immutable version directory -> signed update pointer."""
import hashlib
import json
import mmap
import re
import shutil
import subprocess
import tempfile
import time
import zipfile
from datetime import datetime, timezone
from pathlib import Path

INBOX = Path("/inbox")
OUT = Path("/out")
STATUS = Path("/status")
KEY = Path("/key.pem")
PACKAGE = re.compile(r"wisland-rs-v((?:0|[1-9]\d{0,7})(?:\.(?:0|[1-9]\d{0,7})){2})-windows-x86_64\.zip", re.ASCII)
BINARY = "wisland-app.exe"
ALLOWED = {BINARY, "assets/", "assets/wisland.ico", "config.example.json", "README.md", "LICENSE"}
MAX_BYTES = 128 * 1024 * 1024


def version(text):
    return tuple(map(int, text.removeprefix("v").split(".")))


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def write_json(path, value):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    tmp.chmod(0o644)
    tmp.replace(path)


def status(state, package, message):
    result = dict(state=state, file=package, message=message,
                  utc=datetime.now(timezone.utc).isoformat(timespec="seconds"))
    write_json(STATUS / "result.json", result)
    print(json.dumps(result, ensure_ascii=False), flush=True)


def sign(data):
    payload = json.dumps(data, separators=(",", ":"), sort_keys=True)
    with tempfile.NamedTemporaryFile() as body:
        body.write(payload.encode("ascii"))
        body.flush()
        signature = subprocess.run(
            ["openssl", "pkeyutl", "-sign", "-inkey", str(KEY), "-rawin", "-in", body.name],
            timeout=10, check=True, capture_output=True
        ).stdout
    if len(signature) != 64:
        raise ValueError("签名长度错误")
    return {"payload": payload, "signature": signature.hex()}


def publish(src, tag):
    dest = OUT / "releases" / tag
    if not 0 < src.stat().st_size <= MAX_BYTES:
        raise ValueError("压缩包大小超出限制")
    with tempfile.TemporaryDirectory(dir=OUT, prefix=".stage-") as folder:
        stage = Path(folder)
        package = stage / src.name
        shutil.copyfile(src, package)
        package.chmod(0o644)
        binary = stage / BINARY
        with zipfile.ZipFile(package) as archive:
            names = archive.namelist()
            if len(names) != len(set(names)) or set(names) - ALLOWED or BINARY not in names:
                raise ValueError("ZIP 根目录须包含 wisland-app.exe，不允许私有配置或其他未批准文件")
            if sum(i.file_size for i in archive.infolist()) > MAX_BYTES:
                raise ValueError("解压后文件超出限制")
            if archive.testzip() is not None:
                raise ValueError("ZIP 校验失败")
            with archive.open(BINARY) as data, binary.open("wb") as f:
                shutil.copyfileobj(data, f)
        binary.chmod(0o644)
        size = binary.stat().st_size
        with binary.open("rb") as f:
            header = f.read(4096)
            offset = int.from_bytes(header[60:64], "little")
            if size < 1_000_000 or not header.startswith(b"MZ") or header[offset:offset+6] != b"PE\0\0\x64\x86":
                raise ValueError("不是有效的 Windows x64 程序")
            marker = f"Wisland/{tag[1:]} (Windows x64)".encode()
            with mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as exe:
                if exe.find(marker) == -1:
                    raise ValueError("程序内置版本号与包名不一致，或使用了旧更新器")
        data = dict(schema=1, product="wisland-windows-x64", version=tag, size=size,
                    sha256=digest(binary), zip_sha256=digest(package))
        envelope = sign(data)
        if dest.exists():
            # Recover a crash after the directory rename, never replace a released version.
            if digest(dest / BINARY) != data["sha256"] or digest(dest / src.name) != data["zip_sha256"]:
                raise ValueError("该版本已存在，请提高版本号后重新打包")
        else:
            stage.chmod(0o755)
            stage.rename(dest)
        write_json(OUT / "latest.json", envelope)
        return data


def current():
    path = OUT / "latest.json"
    return json.loads(json.loads(path.read_bytes())["payload"]) if path.exists() else None


def main():
    seen = {}
    finished = set()
    status("ready", "", "等待上传，当前版本 " + (current() or {}).get("version", "无"))
    while True:
        try:
            latest = current()
            files = {}
            for path in INBOX.iterdir():
                match = PACKAGE.fullmatch(path.name)
                if not match or path.is_symlink() or not path.is_file():
                    continue
                tag = "v" + match[1]
                stat = path.stat()
                files[path] = (stat.st_size, stat.st_mtime_ns, tag)
            for path, stamp in sorted(files.items(), key=lambda item: version(item[1][2]), reverse=True):
                tag = stamp[2]
                if seen.get(path) != stamp or (latest and version(tag) < version(latest["version"])):
                    continue
                if latest and tag == latest["version"]:
                    if stamp not in finished:
                        if digest(path) != latest["zip_sha256"]:
                            status("rejected", path.name, "已发布版本不能覆盖，请使用更高版本号")
                        finished.add(stamp)
                    continue
                if stamp in finished:
                    continue
                try:
                    latest = publish(path, tag)
                    status("published", path.name, "已发布 " + tag + "，SHA-256 " + latest["sha256"])
                    finished.add(stamp)
                except (ValueError, zipfile.BadZipFile, RuntimeError, NotImplementedError) as exc:
                    status("rejected", path.name, str(exc))
                    finished.add(stamp)
            seen = files
            finished.intersection_update(files.values())
        except Exception as exc:
            status("error", "", str(exc))
        time.sleep(5)


if __name__ == "__main__":
    main()
