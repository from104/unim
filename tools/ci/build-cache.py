#!/usr/bin/env python3
"""이전 빌드의 컴파일 결과(target/)를 다음 빌드가 이어 쓰게 한다.

tools/build-linux-matrix.sh 가 배포판마다 따로 둔 보관함(UNIM_BUILD_CACHE)을 소스
폴더에 잇는다. 그 변수가 없는 곳(CI, 배포본 빌드)에서는 부르지 않으므로 늘 처음부터 빌드한다.

cargo 는 내용이 아니라 수정 시각으로 다시 컴파일할지 정한다. 갓 푼 소스의 시각을 그대로
두면 보관함보다 오래된 시각 때문에 다른 커밋의 결과를 그대로 쓰는 사고가 난다. 그래서
지난번과 내용이 같은 파일에는 지난번 시각을, 나머지에는 지금 시각을 준다.

사용법: 소스 루트에서 tools/ci/build-cache.py <보관함>
"""
import hashlib, json, os, shutil, subprocess, sys, time

LIMIT = 25 * 1024**3  # cargo 는 안 쓰는 결과를 지우지 않는다. 넘으면 비우고 다시 쌓는다.
SKIP = {".git", "target", "debs", "rpms", "dist", "packaging/rpm/build"}


def digests():
    """{상대 경로: 내용 지문}. 폴더는 들어 있는 이름들이 지문이다(폴더를 지켜보는 build.rs 몫)."""
    out = {}
    for top, dirs, files in os.walk("."):
        rel = os.path.relpath(top, ".")
        join = (lambda n: n) if rel == "." else (lambda n: f"{rel}/{n}")
        dirs[:] = [d for d in dirs if join(d) not in SKIP]
        names = sorted(n for n in dirs + files if join(n) not in SKIP)
        names += [os.readlink(f"{top}/{n}") for n in names if os.path.islink(f"{top}/{n}")]
        out[rel] = hashlib.sha256("\0".join(names).encode()).hexdigest()
        for name in files:
            path = join(name)
            if path not in SKIP and not os.path.islink(path):
                with open(path, "rb") as f:
                    out[path] = hashlib.file_digest(f, "sha256").hexdigest()
    return out


def size(path):
    return int(subprocess.run(["du", "-sb", path], capture_output=True, text=True, check=True).stdout.split()[0])


def main():
    cache = sys.argv[1]
    target, state_file = f"{cache}/target", f"{cache}/state.json"
    try:
        with open(state_file) as f:
            state = json.load(f)
    except (FileNotFoundError, ValueError):
        state = {}
    rustc = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    # 배포판의 gcc·라이브러리가 바뀌면 cargo 는 모르고 옛 C·C++ 결과를 그대로 쓴다.
    query = ["dpkg-query", "-W"] if shutil.which("dpkg-query") else ["rpm", "-qa"]
    installed = subprocess.run(query, capture_output=True, text=True, check=True).stdout
    tools = hashlib.sha256((rustc + "\n".join(sorted(installed.splitlines()))).encode()).hexdigest()
    why = None
    if state.get("tools") != tools:
        why = "처음이거나 Rust·배포판 꾸러미가 바뀜"
    elif os.path.isdir(target) and size(target) > LIMIT:
        why = "보관함이 너무 커짐"
    if why:
        print(f"빌드 보관함 비움: {why}")
        shutil.rmtree(target, ignore_errors=True)
        state = {}
    os.makedirs(target, exist_ok=True)

    now, old, files, changed = time.time_ns(), state.get("files", {}), {}, 0
    for path, digest in digests().items():
        before = old.get(path)
        if before and before[0] == digest:
            files[path] = before
        else:
            files[path] = [digest, now]
            changed += 1
    # 폴더 시각이 안쪽 파일을 건드리며 바뀌지 않도록 시각만 고친다(내용·이름은 그대로).
    for path, (_, mtime) in files.items():
        os.utime(path, ns=(mtime, mtime))
    # 도중에 죽으면 다음에 모두 바뀐 것으로 보도록 옛 기록을 먼저 지우지 않고 한 번에 바꾼다.
    with open(state_file + ".tmp", "w") as f:
        json.dump({"tools": tools, "files": files}, f)
    os.replace(state_file + ".tmp", state_file)

    if os.path.lexists("target"):
        sys.exit("target 이 이미 있다 — 갓 푼 소스에서 돌릴 것")
    os.symlink(target, "target")
    print(f"빌드 보관함 이음: 파일 {len(files)}개 중 {changed}개가 지난 빌드와 다름")


main()
