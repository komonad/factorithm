"""Assemble and verify the offline and Windows distributions from one Pages build."""

import base64
import gzip
import hashlib
import json
import subprocess
import sys
import tomllib
import zipfile
import zlib
from pathlib import Path


def sha(blob):
    return hashlib.sha256(blob).hexdigest()


def check(ok, message):
    if not ok:
        raise ValueError(message)


def main(site, exe, output):
    version = tomllib.loads(Path("Cargo.toml").read_text("utf8"))["package"]["version"]
    name = f"Factorithm-{version}-windows-x64"
    html = f"Factorithm-{version}.html"
    manifest = json.loads((site / "version.json").read_bytes())
    check(
        manifest["version"] == version and manifest["offline"] == html, "site version"
    )
    cli = subprocess.check_output([exe.resolve(), "--version"], encoding="utf8").strip()
    check(cli == f"factorithm {version}", "CLI version")
    files = {
        "Factorithm.html": (site / html).read_bytes(),
        "factorithm.exe": exe.read_bytes(),
        "LICENSE": Path("LICENSE").read_bytes(),
        "CHANGELOG.md": Path("CHANGELOG.md").read_bytes(),
    }
    payload = (
        files["Factorithm.html"]
        .split(b"<script>globalThis.fbgBundle=")[1]
        .split(b"</script>")[0]
    )
    wasm = gzip.decompress(base64.b64decode(json.loads(payload)["wasmGzip"]))
    check(sha(wasm) == manifest["wasm_sha256"], "offline engine")
    records = json.loads(Path("web/measurements.json").read_bytes())
    gallery = {e["id"] for e in json.loads(Path("web/gallery.json").read_bytes())}
    lines = [
        f"# Factorithm {version}",
        "",
        "双击 `Factorithm.html` 打开离线生成器。`blueprints` 目录提供施工图，接入基地原料与电网即可使用。`fixtures` 目录保留带 Editor Extensions 接口的测试图。",
        "",
        "在解压目录打开 PowerShell，运行 `.\\factorithm.exe generate examples/rocket-90.json -o output/rocket` 生成蓝图。",
        "",
        "## 示例",
        "",
        "| 方案 | 进深 × 宽度 | 生产建筑占地率 | 配置 | 蓝图 | 实测 |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for entry in json.loads((site / "examples.json").read_bytes()):
        if "result" not in entry:
            continue
        key = entry["id"]
        gallery.remove(key)
        result = entry["result"]
        record = result["measurement"]
        check(result["generator_version"] == version, key)
        check(
            record == records[key]
            and sha(result["blueprint"].encode()) == record["blueprint_sha256"],
            key,
        )
        files[f"examples/{key}.json"] = Path(f"examples/{key}.json").read_bytes()
        built = result.get("construction_blueprint")
        check(built and sha(built.encode()) == record.get("construction_sha256"), key + " construction")
        construction = json.loads(zlib.decompress(base64.b64decode(built[1:])))["blueprint"]
        check(all(not e["name"].startswith("ee-") for e in construction["entities"]), key + " fixture")
        files[f"blueprints/{key}.txt"] = (built + "\n").encode()
        files[f"fixtures/{key}.txt"] = (result["blueprint"] + "\n").encode()
        files[f"measurements/{key}.json"] = (
            json.dumps(record, ensure_ascii=False, indent=2) + "\n"
        ).encode()
        m = result["metrics"]
        lines.append(
            f"| {entry['title']} | {m['depth']} × {m['interface_width']} | {m['machine_occupancy']:.1%} "
            f"| [JSON](examples/{key}.json) | [TXT](blueprints/{key}.txt) | [JSON](measurements/{key}.json) |"
        )
    check(not gallery, f"missing examples {gallery}")
    files["README.md"] = ("\n".join(lines) + "\n").encode()
    files["SHA256SUMS"] = "".join(
        f"{sha(v)}  {k}\n" for k, v in sorted(files.items())
    ).encode()
    output.mkdir(exist_ok=True, parents=True)
    archive = output / (name + ".zip")
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for path, content in sorted(files.items()):
            z.writestr(f"{name}/{path}", content)
    with zipfile.ZipFile(archive) as z:
        check(z.testzip() is None, "invalid archive")
    (output / html).write_bytes(files["Factorithm.html"])
    (output / "SHA256SUMS.txt").write_bytes(
        "".join(
            f"{sha(p.read_bytes())}  {p.name}\n" for p in (archive, output / html)
        ).encode()
    )
    notes = files["CHANGELOG.md"].decode().split("\n## ", 2)[1]
    heading, body = notes.split("\n", 1)
    check(heading.split()[0] == version, "changelog version")
    (output / "notes.md").write_text(
        body.strip()
        + "\n\n[在线使用](https://factorithm.pages.dev/) · [示例库](https://factorithm.pages.dev/?example=rocket-90)\n",
        encoding="utf8",
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
