"""生成电路板：放元件、自动布线、KiCad 规则检查，再导出打样文件。

运行： python hardware/make_pcb.py      （需要安装 KiCad 10 和 Node.js）
"""
import csv
import json
import os
import shutil
import subprocess
import sys
import tempfile
import zipfile
from collections import Counter
from pathlib import Path

import circuit
import layout as L

HERE = Path(__file__).resolve().parent
OUT = HERE / "output"
sys.stdout.reconfigure(encoding="utf-8")


def find_kicad():
    roots = [Path(os.environ.get("LOCALAPPDATA", "")) / "Programs/KiCad", Path("C:/Program Files/KiCad")]
    found = sorted(cli.parent.parent for root in roots for cli in root.glob("*/bin/kicad-cli.exe"))
    if not found:
        raise SystemExit("没有找到 KiCad，请先从 kicad.org 安装")
    return found[-1]


KICAD = find_kicad()


def run(*command, check=True):
    done = subprocess.run([str(c) for c in command], capture_output=True, text=True, encoding="utf-8", errors="replace")
    if check and done.returncode:
        raise RuntimeError(f"{Path(str(command[0])).name} 失败：\n{done.stdout}\n{done.stderr}")
    return done.stdout + (done.stderr if done.returncode else "")


def cli(*command, **options):
    return run(KICAD / "bin/kicad-cli.exe", *command, **options)


# 打样厂四层板的常规能力之内（毫米）
RULES = {"min_clearance": 0.1, "min_track_width": 0.15, "min_copper_edge_clearance": 0.3, "min_hole_clearance": 0.25,
         "min_hole_to_hole": 0.25, "min_through_hole_diameter": 0.3, "min_via_diameter": 0.5, "min_via_annular_width": 0.13}
# 只影响丝印好不好看，或者 KiCad 没登记封装库，都不影响电路
IGNORED = ["silk_edge_clearance", "silk_overlap", "silk_over_copper", "lib_footprint_issues"]


def write_project(path):
    netclass = {"name": "Default", "clearance": 0.1, "track_width": 0.2, "via_diameter": 0.6, "via_drill": 0.3}
    path.write_text(json.dumps({
        "board": {"design_settings": {"rules": RULES, "rule_severities": dict.fromkeys(IGNORED, "ignore")}},
        "net_settings": {"classes": [netclass], "meta": {"version": 4}},
        "meta": {"filename": path.name, "version": 3}}, ensure_ascii=False, indent=2), "utf-8")


# 自己焊的元件（插件和 Pico），其余交给工厂贴片
HAND = ("USB-A", "2x4", "轻触开关", "树莓派")
LAYERS = "F.Cu,In1.Cu,In2.Cu,B.Cu,F.Paste,B.Paste,F.Silkscreen,B.Silkscreen,F.Mask,B.Mask,Edge.Cuts"


def export(name, parts, board, work):
    """打样文件（Gerber + 钻孔）和贴片用的两张表。"""
    gerber = work / "gerber"
    gerber.mkdir()
    cli("pcb", "export", "gerbers", "--layers", LAYERS, "--subtract-soldermask", "-o", f"{gerber}/", board)
    cli("pcb", "export", "drill", "--excellon-separate-th", "-o", f"{gerber}/", board)
    files = sorted(f for f in gerber.iterdir() if f.suffix != ".gbrjob")
    if len(files) != len(LAYERS.split(",")) + 2 or any(f.stat().st_size < 200 for f in files):
        raise RuntimeError(f"打样文件不完整：{[f.name for f in files]}")
    with zipfile.ZipFile(OUT / f"{name}-打样文件.zip", "w", zipfile.ZIP_DEFLATED) as archive:
        for file in files:
            archive.write(file, file.name.replace(name, "ShibaFlip").replace("电路板", "board"))
    machine = {ref: part for ref, part in parts.items() if not part[0].startswith(HAND)}
    table = work / "pos.csv"
    cli("pcb", "export", "pos", "--format", "csv", "--units", "mm", "-o", table, board)
    with open(table, encoding="utf-8") as file:
        rows = {row["Ref"]: row for row in csv.DictReader(file)}
    if missing := set(machine) - set(rows):
        raise RuntimeError(f"贴片坐标缺少 {sorted(missing)}")
    with open(OUT / f"{name}-贴片坐标.csv", "w", newline="", encoding="utf-8-sig") as file:
        writer = csv.writer(file)
        writer.writerow(["Designator", "Mid X", "Mid Y", "Layer", "Rotation"])
        for ref in machine:
            writer.writerow([ref, rows[ref]["PosX"], rows[ref]["PosY"], "Top", rows[ref]["Rot"]])
    groups = {}
    for ref, (value, package, *_rest) in machine.items():
        groups.setdefault((value, package), []).append(ref)
    with open(OUT / f"{name}-贴片清单.csv", "w", newline="", encoding="utf-8-sig") as file:
        writer = csv.writer(file)
        writer.writerow(["Comment", "Designator", "Footprint"])
        for (value, package), refs in groups.items():
            writer.writerow([value, ",".join(refs), package])
    return f"  已导出打样文件；工厂贴片 {len(machine)} 个，自己焊 {len(parts) - len(machine)} 个"


def make(name, parts, work):
    board = OUT / f"{name}-电路板.kicad_pcb"
    OUT.mkdir(exist_ok=True)
    write_project(board.with_suffix(".kicad_pro"))
    files = {key: str(work / f"{key}.json") for key in ("pads", "routes")}
    job = work / "job.json"
    job.write_text(json.dumps({"name": name, "parts": parts, "board": str(board),
                               "library": str(KICAD / "share/kicad/footprints"), **files}), "utf-8")
    python = KICAD / "bin/python.exe"
    log = [f"== {name}"]
    run(python, HERE / "pcb/board.py", "build", job)
    log.append(run("node", HERE / "pcb/route.js", files["pads"], files["routes"], check=False).rstrip())
    if not Path(files["routes"]).exists():
        return False, "\n".join(log)
    routes = json.loads(Path(files["routes"]).read_text("utf-8"))
    run(python, HERE / "pcb/board.py", "finish", job)
    write_project(board.with_suffix(".kicad_pro"))   # KiCad 保存时会改写，这里写回来
    report = work / "drc.json"
    cli("pcb", "drc", "--format", "json", "--severity-all", "-o", report, board)
    result = json.loads(report.read_text("utf-8"))
    problems = result["violations"] + result["unconnected_items"]
    for (severity, kind), count in Counter((p["severity"], p["type"]) for p in problems).items():
        log.append(f"  {severity} {kind}: {count}")
        for p in [p for p in problems if p["type"] == kind][:6 if severity == "error" else 1]:
            log.append("    " + p["description"][:110] + " | " + " / ".join(
                f"{i['description'][:60]} @{i['pos']['x'] - 100:.2f},{100 - i['pos']['y']:.2f}" for i in p["items"]))
    good = not routes["unresolved"] and not any(p["severity"] == "error" for p in problems)
    log.append("  KiCad 规则检查通过" if good else "  没有通过")
    for old in ("打样文件.zip", "贴片坐标.csv", "贴片清单.csv"):
        (OUT / f"{name}-{old}").unlink(missing_ok=True)   # 没通过时不留下旧文件，避免误下单
    if good:
        log.append(export(name, parts, board, work))
    for side in ("top", "bottom"):
        cli("pcb", "render", "--side", side, "--background", "opaque", "-w", "1600", "-h", "1200",
            "-o", OUT / f"{name}-电路板-{'正面' if side == 'top' else '背面'}.png", board)
    return good, "\n".join(log)


def main():
    if errors := circuit.check():
        raise SystemExit("接线检查没有通过：\n" + "\n".join(errors))
    with tempfile.TemporaryDirectory() as folder:
        good, log = make(L.MODULE.name, circuit.MODULE, Path(folder))
    print(log)
    raise SystemExit(0 if good else 1)


if __name__ == "__main__":
    main()
