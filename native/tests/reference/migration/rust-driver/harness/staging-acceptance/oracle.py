"""Disposable oracle for the acceptance harness, not a compliant production migrator."""
from __future__ import annotations

import json
import os
from pathlib import Path
import stat
import sys

HERE = Path(__file__).resolve().parent
PIN = "11bcbf23d30b2332483e78bbcd29b3be6cebdbb6"
ROUTE = "gemini-zrok-route.json"
RESUME = "gemini-zrok-resume.json"
ACTIVE_FILES = {"settings.json", "activity.jsonl", "route-evidence.json"}


class Blocked(Exception):
    pass


class ShortWrite(Exception):
    pass


def fsync_dir(path: Path) -> None:
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def read_regular(path: Path) -> bytes:
    # Solely a guarded fixture I/O seam; production needs pinned owner/dirfd and
    # OS-specific access policy rather than path checks like this sample.
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        metadata = os.fstat(fd)
        if (
            not stat.S_ISREG(metadata.st_mode)
            or metadata.st_nlink != 1
            or metadata.st_uid != os.geteuid()
            or stat.S_IMODE(metadata.st_mode) != 0o600
        ):
            raise IsADirectoryError("expected private regular fixture file")
        with os.fdopen(fd, "rb", closefd=False) as f:
            data = f.read((512 * 1024) + 1)
        if len(data) > 512 * 1024:
            raise OSError("excess fixture size")
        return data
    finally:
        os.close(fd)


def require_private_directory(path, *, optional=False):
    try:
        information = path.lstat()
    except FileNotFoundError:
        if optional:
            return
        raise Blocked("missing-fixture-directory") from None
    if (
        not stat.S_ISDIR(information.st_mode)
        or information.st_uid != os.geteuid()
        or stat.S_IMODE(information.st_mode) != 0o700
    ):
        raise Blocked("unsafe-fixture-directory")


def write_file(path: Path, contents: bytes, *, short=False) -> None:
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    try:
        # Inject an actual persisted prefix and a short count. It is not a claim
        # that the host itself experienced a short system call or ran out of space.
        sent = os.write(fd, contents[:7] if short else contents)
        os.fsync(fd)
        if sent != len(contents):
            raise ShortWrite
    finally:
        os.close(fd)


def move(src: Path, dst: Path) -> None:
    if dst.exists():
        raise Blocked("destination-already-exists")
    os.rename(src, dst)
    fsync_dir(dst.parent)


def at(fault, point):
    if fault == point:
        os._exit(75)


def wire(value: dict) -> bytes:
    return (json.dumps(value, sort_keys=True) + "\n").encode()


class Fixture:
    def __init__(self, argument):
        self.root = Path(argument).resolve(strict=True)
        if (
            self.root.parent != HERE
            or not self.root.name.startswith(".comgu-acceptance-")
            or self.root.stat().st_uid != os.geteuid()
            or stat.S_IMODE(self.root.stat().st_mode) != 0o700
        ):
            raise Blocked("refusing-nonfixture-root")
        self.source = self.root / "legacy"
        self.state = self.root / "state"
        self.stage = self.state / "staging"
        self.backup = self.state / "backup"
        self.current = self.state / "current"
        self.retired = self.state / "retired"
        marker = json.loads(read_regular(self.root / "fixture.json"))
        if marker.get("kind") != "synthetic-only" or marker.get("reference") != PIN:
            raise Blocked("unsupported-reference")
        require_private_directory(self.source)
        for directory in (self.state, self.stage, self.backup, self.current, self.retired,
                          self.state / "backup-building"):
            require_private_directory(directory,optional=True)

    def checkpoint(self, phase: str):
        temp = self.state / "journal.tmp"
        write_file(temp, wire({"schema":1, "phase":phase}))
        os.replace(temp, self.state / "journal.json")
        fsync_dir(self.state)

    def phase(self):
        try:
            phase = json.loads(read_regular(self.state / "journal.json"))
        except FileNotFoundError:
            return None
        if phase.get("schema") != 1 or phase.get("phase") not in {
            "backup-ready", "staged", "committed", "rolling-back", "rolled-back"
        }:
            raise Blocked("invalid-journal")
        return phase["phase"]

    def source_files(self):
        contents = {}
        for name in ("config.json","activity.jsonl",ROUTE,RESUME):
            try:
                contents[name] = read_regular(self.source / name)
            except FileNotFoundError:
                if name == "config.json":
                    raise Blocked("missing-existing-settings") from None
                if name == "activity.jsonl":
                    raise Blocked("missing-test-event-fixture") from None
            except OSError:
                reason = "unreadable-route" if name in (ROUTE, RESUME) else "unreadable-source"
                raise Blocked(reason) from None
        return contents

    def ensure_backup(self, contents):
        if self.backup.exists():
            if {p.name for p in self.backup.iterdir()} != set(contents) or any(
                read_regular(self.backup / name) != data for name,data in contents.items()
            ):
                raise Blocked("source-or-backup-changed")
            return
        pending = self.state / "backup-building"
        pending.mkdir(mode=0o700, exist_ok=True)
        for name, data in contents.items():
            write_file(pending / name, data)
        fsync_dir(pending)
        move(pending, self.backup)

    @staticmethod
    def project(contents):
        # An inert label only. No endpoint URL or pairing/generation evidence survives
        # into this mock current tree; originals are retained solely in private backup.
        if ROUTE not in contents:
            evidence = "missing"
        else:
            try:
                stopped = json.loads(contents.get(RESUME,b"null")) == {"schema":1,"active":False}
            except ValueError:
                stopped = False
            evidence = "saved-stop" if stopped else "saved-unverified"
        return {
            "settings.json":contents["config.json"],
            "activity.jsonl":contents["activity.jsonl"],
            "route-evidence.json":wire({"zrok":evidence,"activation":"none"}),
        }

    def migrate(self, fault):
        phase = self.phase()
        if phase == "rolled-back":
            if self.current.exists() or not self.retired.is_dir():
                raise Blocked("invalid-rolled-back-generation")
            return "already-rolled-back"
        if phase == "rolling-back":
            raise Blocked("rollback-needs-reconciliation")
        if phase == "committed":
            if not self.current.is_dir() or {p.name for p in self.current.iterdir()} != ACTIVE_FILES:
                raise Blocked("invalid-current-generation")
            return "already-committed"
        contents = self.source_files()
        projected = self.project(contents)
        self.state.mkdir(mode=0o700, exist_ok=True)
        fsync_dir(self.root)
        if self.current.exists():
            if (phase != "staged" or self.stage.exists() or not self.backup.is_dir()
                or {p.name for p in self.current.iterdir()} != ACTIVE_FILES
                or any(read_regular(self.current / name) != data for name,data in projected.items())):
                raise Blocked("unverified-already-visible-generation")
            self.ensure_backup(contents)
            self.checkpoint("committed")
            return "reconciled"
        self.ensure_backup(contents)
        self.checkpoint("backup-ready")
        at(fault,"after-backup")
        self.stage.mkdir(mode=0o700, exist_ok=True)
        partial = self.stage / "route.partial"
        if fault == "half-route":
            data = contents[ROUTE]
            write_file(partial,data[:len(data)//2])
            fsync_dir(self.stage)
            os._exit(75)
        partial.unlink(missing_ok=True)  # Own synthetic scratch only, never source or backup.
        try:
            for name,data in projected.items():
                write_file(self.stage / name,data,short=(fault=="short-settings" and name=="settings.json"))
        except ShortWrite:
            fsync_dir(self.stage)
            raise
        fsync_dir(self.stage)
        self.checkpoint("staged")
        at(fault,"after-stage")
        move(self.stage,self.current)
        at(fault,"after-promotion")
        self.checkpoint("committed")
        return "committed"

    def rollback(self,fault):
        phase = self.phase()
        if phase == "rolled-back":
            if self.current.exists() or not self.retired.is_dir():
                raise Blocked("invalid-rolled-back-generation")
            return "already-rolled-back"
        if phase not in ("committed","rolling-back"):
            raise Blocked("no-committed-generation")
        if phase == "committed":
            self.checkpoint("rolling-back")
        if self.current.is_dir() and not self.retired.exists():
            move(self.current,self.retired)
            at(fault,"after-retire")
        elif self.current.exists() or not self.retired.is_dir():
            raise Blocked("ambiguous-rollback-generation")
        self.checkpoint("rolled-back")
        return "rolled-back"


def main(argv):
    if len(argv) != 4:
        return 2
    _, directory, op, fault = argv
    if (op,fault) not in {
        ("migrate","none"),("migrate","after-backup"),("migrate","after-stage"),
        ("migrate","after-promotion"),("migrate","half-route"),("migrate","short-settings"),
        ("rollback","none"),("rollback","after-retire"),
    }:
        return 2
    try:
        target = Fixture(directory)
        status = target.migrate(fault) if op == "migrate" else target.rollback(fault)
    except Blocked as err:
        print(json.dumps({"status":str(err)}))
        return 3
    except ShortWrite:
        print('{"status":"write-incomplete"}')
        return 28
    except (OSError, ValueError, KeyError, AttributeError):
        print('{"status":"invalid-fixture-or-io"}')
        return 3
    print(json.dumps({"status":status}))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
