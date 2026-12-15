"""Reproduce the SemVer trial using a fresh directory, without altering the input.
Python 3 standard library. The Rust engine and tests run as real subprocesses."""
from pathlib import Path
import argparse, difflib, hashlib, json, shutil, subprocess, sys
from mcp_client import exercise

def check(ok, msg):
    if not ok:
        raise RuntimeError(msg)

def dump(p,v):
    p.write_text(json.dumps(v,ensure_ascii=False,indent=2)+"\n",encoding="utf-8")

def change(root):
    p=root/"src/parse.rs"
    e=root/"src/error.rs"
    source=p.read_bytes()
    old=e.read_bytes()
    a=source.index(b"/// Error parsing")
    b=source.index(b"impl FromStr for Version")
    item=source[a:b]
    check(b"pub struct Error {" in item and b"use crate::parse::Error;\n" in old,"unsupported semver layout")
    p.write_bytes(source[:a]+b"pub use crate::error::Error;\n\n"+source[b:])
    e.write_bytes(old.replace(b"use crate::parse::Error;\n",b"").replace(b"pub(crate) enum ErrorKind",item+b"pub(crate) enum ErrorKind"))

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for key in ["source","arch","out"]:
        parser.add_argument("--"+key,required=True,type=Path)
    opt=parser.parse_args()
    root=Path(__file__).resolve().parents[1]
    src=opt.source.resolve(strict=True)
    engine=opt.arch.resolve(strict=True)
    out=opt.out.resolve()
    check(not out.is_relative_to(src) and not out.exists(),"choose a new destination outside the source")
    vcs=json.loads((src/".cargo_vcs_info.json").read_text())["git"]["sha1"]
    check(vcs=="7625c7aa3f0e8ba21e099d1765bcebcb72aa8816","requires the published semver 1.0.28 crate")
    out.mkdir(parents=True)
    a,b=out/"base",out/"candidate"
    for dest in [a,b]:
        shutil.copytree(src,dest,ignore=shutil.ignore_patterns("target",".git",".env*",".cargo-ok"))
    report=out/"evidence"
    report.mkdir()
    flags=["--root",str(a),"--candidate",str(b),"--state",str(out/"state")]
    for item in ["policy","forecast","catalog"]:
        flags+=["--"+item,str(root/"examples"/("semver-"+item+".json"))]
    def invoke(*args):
        buf=subprocess.check_output([str(engine),*args],encoding="utf-8")
        return json.loads(buf) if buf.strip() else None
    observed=invoke("inspect","--root",str(a))
    def apply(batch):
        check(batch["kind"]=="move_symbol" and batch["subject"]=="Error","unexpected operation")
        check(set(batch["files"])=={"src/error.rs","src/parse.rs"},"wrong scope")
        change(b)
    with (report/"mcp.jsonl").open("w",encoding="utf-8",newline="\n") as log:
        outcome=exercise([str(engine),"mcp","--stdio",*flags,"--runner","rustc"],log,apply)
    actual=invoke("inspect","--root",str(b))
    delta="".join("".join(difflib.unified_diff((a/p).read_text().splitlines(True),(b/p).read_text().splitlines(True),fromfile="a/"+p,tofile="b/"+p)) for p in ["src/parse.rs","src/error.rs"])
    (report/"semver.patch").write_text(delta,encoding="utf-8",newline="\n")
    shutil.copyfile(src/"LICENSE-MIT",report/"SemVer-LICENSE-MIT")
    for tag,obj in [("before",observed),("after",actual)]:
        dump(report/(tag+".json"),obj["graph"])
        dump(report/(tag+"-coverage.json"),obj["coverage"])
    invoke("render","--graph",str(report/"before.json"),"--target",str(report/"after.json"),"--out",str(report/"map"))
    blind=invoke("optimize","--root",str(a),"--mode","ticket","--state",str(out/"automatic-state"),
        "--policy",str(root/"examples/semver-policy.json"),"--forecast",str(root/"examples/semver-forecast.json"))
    dump(report/"without-catalog.json",blind)
    transcript=[json.loads(line) for line in (report/"mcp.jsonl").read_text(encoding="utf-8").splitlines()]
    replies={m["id"]:m["result"]["structuredContent"] for m in transcript if "result" in m and "structuredContent" in m["result"]}
    def result(tool):
        req=next(m for m in transcript if m.get("method")=="tools/call" and m["params"]["name"]==tool)
        return replies[req["id"]]["data"]
    job=result("arch_verify")["job_id"]
    receipt=invoke("receipt",*flags,"--job",job)
    plan=invoke("explain",*flags,"--plan",result("arch_optimize")["job_id"])
    replay=invoke("replay",*flags,"--decision",plan["decision_id"])
    alias=result("arch_claim")["plan_id"]
    check(plan["search"]["best"]["plan_id"]==alias==receipt["artifact"]["plan_id"],"wrong proof identity")
    check(receipt["artifact"]["actual"]==plan["search"]["best"]["target"],"simulation mismatch")
    check(receipt["artifact"]["result"]=="pass" and replay["identical"],"missing proof")
    check(invoke("inspect","--root",str(a))==observed,"base changed")
    check(invoke("inspect","--root",str(b))==actual,"candidate changed")
    check(invoke("inspect","--root",str(src))==observed,"original source changed")
    dump(report/"receipt.json",receipt)
    dump(report/"decision.json",plan)
    dump(report/"replay.json",replay)
    def arcs(v):
        return {(e["from"],e["to"]) for e in v["graph"]["edges"]}
    check(arcs(observed)-arcs(actual)=={("error","parse")} and not arcs(actual)-arcs(observed),"unexpected structural delta")
    totals={"package":"semver","version":"1.0.28","source_commit":vcs,
        "executable_sha256":hashlib.sha256(engine.read_bytes()).hexdigest(),
        "snapshot_id":plan["search"]["snapshot_id"],"plan_id":alias,"candidate_id":receipt["artifact"]["candidate_id"],
        "profiles":["default std","rustc 2021","lib.rs","tests/*.rs"],"checks":receipt["proof"]["checks"],
        "evaluated":plan["search"]["evaluated"],"admissible":plan["search"]["admissible"],
        "edges":[len(arcs(observed)),len(arcs(actual))],
        "public_declarations":[len(observed["public_api"]),len(actual["public_api"])],
        "mcp":outcome,"messages":len(transcript),"calls":len(replies),"replay":replay["identical"]}
    dump(report/"summary.json",totals)
    print(json.dumps(totals,ensure_ascii=False))

if __name__=="__main__":
    main()
