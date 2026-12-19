#!/usr/bin/env python3
"""Stop hook (ADVISORY, never blocks): when a subagent report names a recurring class and nothing followed, tell the
model through hookSpecificOutput.additionalContext (ER-21).
Reads the transcript backwards just far enough to reach the last human message."""
import hashlib, json, os, re, subprocess, sys, tempfile, time

NAME = "recurring-guard"
CHUNK = 2 * 1024 * 1024
MAX_SCAN = int(os.environ.get("RECURRING_GUARD_MAX_SCAN", 96 * 1024 * 1024))
HUMAN = re.compile(rb'"kind"\s*:\s*"human"')
CAND = re.compile(rb'Subagent hand-back|<agent-message|"name"\s*:\s*"(?:AskUserQuestion|Agent|SendMessage)"')
LINE = re.compile(r"^\s*(?:[-*+]\s*)?(?:\*\*|__)?\s*Recurring\s*(?::\s*(?:\*\*|__)?|(?:\*\*|__)\s*:?)\s*(.*)$", re.I)
NONE = re.compile(r"^(none|no new|no\b|n/?a\b|nothing)", re.I)
# A class needs two or more instances (ER-21). A line that says there is only one, or none, names no class, unless it also
# says a second one was seen.
NEGATIVE = re.compile(r"\bonly instance\b|\bfirst (?:instance|time)\b|\bnot (?:yet )?a (?:recurring )?class\b|\bno (?:other|earlier|prior) instance", re.I)
POSITIVE = re.compile(r"\btwice\b|\b(?:second|third|fourth|2nd|3rd) (?:instance|time|occurrence)\b|\bagain\b|\b(?:two|three|four|\d+) (?:earlier |prior |previous )?(?:instances|times|occurrences)\b|\bearlier:", re.I)
FOLLOW = {"AskUserQuestion", "Agent", "SendMessage"}
# One reminder per report line (ER-21): the hashes of the lines already flagged live per session in a small file under
# <git common dir>/paddock/recurring-guard/ (a kept folder, docs/kept-folders.toml; never the repository's tree and never the
# harness's folder). Bounded: the newest KEEP hashes; files of other sessions older than STALE_DAYS are removed. Without a git
# common dir the hook keeps no state and reminds as before.
STATE_SUFFIX = ".json"
KEEP = 200
STALE_DAYS = 30


class TooLarge(Exception):
    pass


def tail_from_last_human(path):
    """Bytes of the transcript from the last human message line to the end."""
    size = os.path.getsize(path)
    want = min(CHUNK, MAX_SCAN)
    with open(path, "rb") as f:
        while True:
            start = max(0, size - want)
            f.seek(start)
            data = f.read(size - start)
            for m in reversed(list(HUMAN.finditer(data))):
                ls = data.rfind(b"\n", 0, m.start()) + 1
                le = data.find(b"\n", m.end())
                line = data[ls:(len(data) if le < 0 else le)]
                try:
                    o = json.loads(line)
                except ValueError:
                    continue
                if o.get("type") == "user" and (o.get("origin") or {}).get("kind") == "human":
                    return data[ls:]
            if start == 0:
                return data
            if want >= MAX_SCAN:
                raise TooLarge("no human message in the last %d MB" % (MAX_SCAN >> 20))
            want *= 2


def text_of(o):
    if o.get("type") == "queue-operation":
        return o.get("content") if isinstance(o.get("content"), str) else ""
    c = (o.get("message") or {}).get("content")
    if isinstance(c, str):
        return c
    if isinstance(c, list):
        return "\n".join(b.get("text", "") for b in c if isinstance(b, dict) and b.get("type") == "text")
    return ""


def recurring_value(report):
    """The class named by the LAST `Recurring:` line outside code fences; '' when none."""
    lines, fenced, found = report.split("\n"), False, None
    for k, line in enumerate(lines):
        if line.strip().startswith("```"):
            fenced = not fenced
            continue
        if fenced:
            continue
        m = LINE.match(line)
        if m:
            val = m.group(1).strip()
            if not val:
                nxt = next((x.strip() for x in lines[k + 1:k + 4] if x.strip()), "")
                val = "" if nxt.startswith("```") else nxt
            found = val
    if found is None:
        return ""
    v = re.sub(r"^[\s*_`\"'(\[]+", "", found)
    if not v or NONE.match(v):
        return ""
    if NEGATIVE.search(v) and not POSITIVE.search(v):
        return ""
    return found.strip("*_` ")


def line_key(text):
    return hashlib.sha256(text.encode("utf-8", "replace")).hexdigest()[:16]


def state_path(tp, cwd):
    """The session's state file, or None when the git common dir cannot be found. The repository is CLAUDE_PROJECT_DIR, then the
    hook input's cwd, then the process cwd, so no state lands in another repository's .git."""
    try:
        r = subprocess.run(["git", "-C", os.environ.get("CLAUDE_PROJECT_DIR") or cwd or os.getcwd(), "rev-parse", "--path-format=absolute", "--git-common-dir"],
                           capture_output=True, text=True, timeout=5)
    except (OSError, subprocess.SubprocessError):
        return None
    common = r.stdout.strip()
    if r.returncode != 0 or not common:
        return None
    return os.path.join(common, "paddock", "recurring-guard", os.path.splitext(os.path.basename(tp))[0] + STATE_SUFFIX)


def load_flagged(path):
    """The list of flagged hashes; [] when there is no file or it is not a list of hashes (it is then rewritten by the next save)."""
    try:
        with open(path, "r", encoding="utf-8") as f:
            v = json.load(f)
        if isinstance(v, list) and all(isinstance(x, str) for x in v):
            return v
    except (OSError, ValueError):
        pass
    return []


def save_flagged(path, hashes):
    """Atomic replace (two sessions at once never see a half-written file; a lost update only repeats one reminder)."""
    d = os.path.dirname(path)
    os.makedirs(d, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix=".rg-", dir=d)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            json.dump(hashes[-KEEP:], f)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def evict_stale(path):
    d, cutoff = os.path.dirname(path) or ".", time.time() - STALE_DAYS * 86400
    try:
        for n in os.listdir(d):
            q = os.path.join(d, n)
            if (n.endswith(STATE_SUFFIX) or n.startswith(".rg-")) and q != path and os.path.isfile(q) and os.path.getmtime(q) < cutoff:
                os.unlink(q)
    except OSError:
        pass


def decide(data):
    tp = data.get("transcript_path")
    if not tp or not os.path.isfile(tp):
        sys.stderr.write("%s: no readable transcript_path; allowing\n" % NAME)
        return None
    blob = tail_from_last_human(tp)
    events, seen = [], set()      # ("report", class) or ("follow",)
    for raw in blob.split(b"\n"):
        if not raw:
            continue
        if not (raw.startswith(b"{") and raw.rstrip().endswith(b"}")):
            sys.stderr.write("%s: a transcript line is not a JSON object; allowing\n" % NAME)
            return None
        if not CAND.search(raw):
            continue
        try:
            o = json.loads(raw)
        except ValueError:
            sys.stderr.write("%s: a transcript line did not parse; allowing\n" % NAME)
            return None
        t = o.get("type")
        if t == "assistant":
            for b in (o.get("message") or {}).get("content") or []:
                if isinstance(b, dict) and b.get("type") == "tool_use" and b.get("name") in FOLLOW:
                    events.append(("follow",))
        elif t in ("queue-operation", "user") and not (t == "user" and (o.get("origin") or {}).get("kind") == "human"):
            if t == "queue-operation" and o.get("operation") != "enqueue":
                continue
            txt = text_of(o)
            if "[Subagent hand-back]" not in txt and "<agent-message" not in txt:
                continue
            if txt in seen:
                continue
            seen.add(txt)
            events.append(("report", recurring_value(txt), txt))
    sp, looked, flagged = None, False, []
    for k, e in enumerate(events):
        if e[0] == "report" and e[1]:
            if not any(x[0] == "follow" for x in events[k + 1:]):
                if not looked:   # git runs only once a report with a class is found
                    looked = True
                    sp = state_path(tp, data.get("cwd"))
                    flagged = load_flagged(sp) if sp else []
                key = line_key(e[2] + "\n" + e[1])   # the whole report, so the same words in a new report remind again
                if key in flagged:
                    continue
                if sp:
                    try:
                        save_flagged(sp, flagged + [key])
                        evict_stale(sp)
                    except OSError as ex:   # remind anyway: a full or read-only folder never hides a finding
                        sys.stderr.write("%s: could not save the state (%s); reminding anyway\n" % (NAME, ex))
                return ("Notice: a report named a recurring class (%s) — propose its fix now (ER-21): ask the user or start it "
                        "under an earlier approval." % e[1][:80])
    return None


def main():
    try:
        data = json.load(sys.stdin)
        if data.get("stop_hook_active") or data.get("agent_id"):
            return
        reason = decide(data)
    except TooLarge as e:
        sys.stderr.write("%s: transcript too large to scan (%s); allowing\n" % (NAME, e))
        return
    except Exception as e:  # never fail closed
        sys.stderr.write("%s: failed (%s); allowing\n" % (NAME, e))
        return
    if reason:
        # Advisory: no `decision: block`; Claude Code shows this as Stop hook feedback, not as a hook error.
        print(json.dumps({"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": reason}}, ensure_ascii=False))


if __name__ == "__main__":
    main()
