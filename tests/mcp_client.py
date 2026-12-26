"""Client d'essai MCP local, Python 3 standard, journal JSONL en clair.

Utiliser une instance de test avec un journal initial vide. Le candidat doit
être préparé en amont. Le client ne modifie aucun fichier du projet.
"""
import argparse
import itertools
import json
from pathlib import Path
import queue
import subprocess
import sys
import threading
import time

VERSION = "2026-07-28"
PREFIX = "io.modelcontextprotocol/"
SIGNALS = "arch://local/signals"
META = {
    PREFIX + "protocolVersion": VERSION,
    PREFIX + "clientInfo": {"name": "arch-smoke", "version": "1.0"},
    PREFIX + "clientCapabilities": {},
}
TOOLS = {"arch_" + name for name in (
    "analyze", "optimize", "job", "read", "events", "claim", "renew", "verify", "finish"
)}  # arch_diff needs a Git repository: see tests/worktree.rs
TIMEOUT = 180


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


def encode(message):
    return json.dumps(message, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


class Session:
    def __init__(self, command, transcript, ids):
        self.command, self.transcript, self.ids = command, transcript, ids
        self.inbox = queue.Queue()
        self.pending = {}
        self.subscription = None
        self.ack = False
        self.updates = 0
        self.called = set()

    def __enter__(self):
        self.process = subprocess.Popen(self.command, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.thread = threading.Thread(target=self.pump, daemon=True)
        self.thread.start()
        return self

    def pump(self):
        try:
            for raw in self.process.stdout:
                self.inbox.put(raw)
        finally:
            self.inbox.put(None)

    def record(self, message):
        self.transcript.write(encode(message) + "\n")
        self.transcript.flush()

    def __exit__(self, exc_type, exc, tb):
        proc = self.process
        try:
            proc.stdin.close()
        except BrokenPipeError:
            pass
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        self.thread.join(timeout=3)
        # Conserver aussi les éventuelles réponses de clôture de l'abonnement.
        while not self.inbox.empty():
            raw = self.inbox.get_nowait()
            if raw:
                self.decode(raw)
        proc.stdout.close()
        if exc_type is None:
            check(proc.returncode == 0, f"Sortie du serveur avec le code {proc.returncode}")

    def decode(self, raw):
        try:
            message = json.loads(raw.decode("utf-8"))
        except (UnicodeError, ValueError):
            self.record({"client_error": "invalid_server_line", "line": raw.decode("utf-8", "replace")})
            raise
        self.record(message)
        return message

    def send(self, method, **params):
        key = next(self.ids)
        request = {"jsonrpc": "2.0", "id": key, "method": method, "params": {"_meta": META, **params}}
        self.record(request)
        self.process.stdin.write((encode(request) + "\n").encode("utf-8"))
        self.process.stdin.flush()
        return key

    def receive(self, deadline):
        try:
            remaining = deadline - time.monotonic()
            check(remaining > 0, "Délai MCP dépassé")
            raw = self.inbox.get(timeout=remaining)
        except queue.Empty as err:
            raise TimeoutError("Pas de réponse du serveur MCP") from err
        check(raw is not None, "Le serveur a fermé sa sortie avant la réponse")
        message = self.decode(raw)
        check(message.get("jsonrpc") == "2.0", "Version JSON-RPC inattendue")
        if "id" in message:
            key = message["id"]
            check("error" not in message, f"Erreur JSON-RPC {key} {message.get('error')}")
            check(key not in self.pending, f"Réponse dupliquée {key}")
            check(key != self.subscription, "Abonnement fermé prématurément")
            self.pending[key] = message["result"]
            return
        method = message["method"]
        if method not in ("notifications/subscriptions/acknowledged", "notifications/resources/updated"):
            return
        params = message["params"]
        check(self.subscription is not None and
              params["_meta"][PREFIX + "subscriptionId"] == self.subscription,
              "Identifiant d’abonnement inattendu")
        if method == "notifications/subscriptions/acknowledged":
            check(SIGNALS in params["notifications"]["resourceSubscriptions"], "Abonnement refusé")
            self.ack = True
        else:
            check(self.ack and params["uri"] == SIGNALS, "Notification hors abonnement")
            self.updates += 1

    def wait(self, predicate, timeout=TIMEOUT):
        deadline = time.monotonic() + timeout
        while not predicate():
            self.receive(deadline)

    def result(self, key):
        self.wait(lambda: key in self.pending)
        result = self.pending.pop(key)
        check(result["resultType"] == "complete", f"Résultat MCP incomplet {key}")
        return result

    def rpc(self, method, **params):
        return self.result(self.send(method, **params))

    def subscribe(self):
        self.subscription = self.send("subscriptions/listen", notifications={"resourceSubscriptions": [SIGNALS]})
        self.wait(lambda: self.ack, 15)

    def start_tool(self, name, args):
        self.called.add(name)
        return self.send("tools/call", name=name, arguments=args)

    def envelope(self, key):
        response = self.result(key)
        body = response["structuredContent"]
        check(body["ok"] is (not response["isError"]), f"Enveloppe incohérente {key}")
        texts = [c["text"] for c in response["content"] if c.get("type") == "text"]
        check(texts and json.loads(texts[0]) == body, f"Texte et sortie structurée différents {key}")
        return body

    def tool(self, name, **args):
        body = self.envelope(self.start_tool(name, args))
        check(body["ok"], f"{name} a échoué {body.get('error')}")
        return body["data"]

    def events(self, after):
        events = []
        while True:
            batch = self.tool("arch_events", after=after, limit=20)
            for event in batch["events"]:
                check(event["seq"] > after, "Séquence du journal non croissante")
                events.append(event)
                after = event["seq"]
            check(after == batch["next"], "Curseur incorrect")
            if not batch["has_more"]:
                return events, after
            check(batch["events"], "Pagination sans progression")

    def read(self, uri, kind):
        data = self.tool("arch_read", uri=uri)
        check(data["kind"] == kind, f"Type de ressource inattendu pour {uri}")
        return data["artifact"]

    def job(self, issued, kind):
        key = issued["job_id"]
        deadline = time.monotonic() + TIMEOUT
        delay = 0.05
        while True:
            job = self.tool("arch_job", job_id=key)
            check(job["job_id"] == key, "Identifiant de tâche incorrect")
            if job["state"] == "done":
                check(job["error"] is None and job["artifact_uri"], "Tâche terminée sans ressource")
                return self.read(job["artifact_uri"], kind)
            check(job["state"] in ("queued", "running"), f"Tâche {key} en échec {job.get('error')}")
            check(time.monotonic() < deadline, f"Délai de la tâche {key} dépassé")
            time.sleep(delay)
            delay = min(delay * 2, 1.0)


def exercise(command, transcript, apply=None):
    ids = itertools.count(1)
    with Session(command, transcript, ids) as c:
        info = c.rpc("server/discover")
        check(VERSION in info["supportedVersions"], "Révision MCP non prise en charge")
        check(info["capabilities"]["resources"]["subscribe"], "Abonnements indisponibles")
        available = {t["name"] for t in c.rpc("tools/list")["tools"]}
        check(TOOLS <= available, f"Outils absents {sorted(TOOLS - available)}")
        c.subscribe()
        check(c.events(0) == ([], 0), "Un état de test neuf avec journal vide est requis")

        analysis = c.tool("arch_analyze", request_id="smoke-analyze", source_id="current",
                          policy_id="current", forecast_id="current")
        snapshot = c.job(analysis, "snapshot")["snapshot_id"]
        before = c.updates
        search = c.tool("arch_optimize", request_id="smoke-optimize", snapshot_id=snapshot,
                        mode="ticket", intent_id="maintain", max_nodes=500)
        plan = c.job(search, "search")
        check(plan["snapshot_id"] == snapshot and plan["decision"] == "refactor.propose",
              f"Aucun plan réservable pour cet instantané. Décision {plan.get('decision')}")
        plan_id = plan["best"]["plan_id"]
        c.wait(lambda: c.updates > before, 15)
        events, cursor = c.events(0)
        matches = [e for e in events if e["kind"] == "refactor.propose"
                   and e["snapshot_id"] == snapshot and e["plan_id"] == plan_id]
        check(len(matches) == 1, "La proposition doit correspondre à un seul événement")
        event_id = matches[0]["event_id"]
        alias = c.read("arch://local/search/" + plan_id, "search")
        check(alias["snapshot_id"] == snapshot and alias["best"] == plan["best"], "Alias de plan incohérent")

        # Deux demandes en vol sur le même transport. Leur ordre de réponse est libre.
        args = dict(event_id=event_id, plan_id=plan_id, snapshot_id=snapshot)
        keys = [c.start_tool("arch_claim", dict(args, request_id="smoke-claim-" + tag))
                for tag in ("a", "b")]
        replies = [c.envelope(k) for k in keys]
        winners = [r["data"] for r in replies if r["ok"]]
        refusals = [r["error"]["code"] for r in replies if not r["ok"]]
        check(len(winners) == len(refusals) == 1 and refusals[0] in ("LEASE_BUSY", "STALE_LEASE"),
              f"Réservation non exclusive ou motif inattendu {refusals}")
        lease = winners[0]
        check(lease["plan_id"] == plan_id and lease["snapshot_id"] == snapshot,
              "Réservation liée au mauvais plan")
        claim = dict(claim_id=lease["claim_id"], epoch=lease["epoch"])
        renewal = c.tool("arch_renew", request_id="smoke-renew", **claim)
        check(all(renewal[k] == v for k, v in claim.items()), "Réservation modifiée au renouvellement")

        if apply is not None:
            apply(lease["first_batch"])
        verification = c.tool("arch_verify", request_id="smoke-verify", plan_id=plan_id,
                              candidate_id="current", **claim)
        proof = c.job(verification, "verification")
        check(proof["plan_id"] == plan_id and proof["candidate_id"], "Preuve mal rattachée")
        check(proof["result"] == "pass" and not proof["failures"] and proof["evidence_ids"],
              f"Vérification {proof['result']}, contrôles en échec {proof.get('failures')}")
        finish = dict(request_id="smoke-finish", outcome="submit",
                      verification_job_id=verification["job_id"], **claim)
        submitted = c.tool("arch_finish", **finish)
        check(submitted["state"] == "ready_for_review" and submitted["claim_id"] == claim["claim_id"],
              "La soumission n’est pas prête pour revue")
        check(TOOLS <= c.called, "Couverture incomplète des outils")

    # Un nouveau processus réutilise le même répertoire d'état et le même acteur.
    with Session(command, transcript, ids) as resumed:
        history, latest = resumed.events(0)
        check(history[:len(events)] == events, "Le journal a changé après redémarrage")
        tail, position = resumed.events(cursor)
        check(tail == history[len(events):] and position == latest, "Reprise du curseur incorrecte")
        check(resumed.tool("arch_finish", **finish) == submitted, "Soumission non idempotente")
        check(resumed.events(latest) == ([], latest), "Événement dupliqué après rejeu")
    return {"tools": len(c.called), "refusal": refusals[0], "verification": proof["result"],
            "state": submitted["state"], "resumed_seq": latest, "replay": "ok"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("arch", "base", "candidate", "state", "policy", "forecast", "catalog", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    opt = parser.parse_args()
    command = [str(opt.arch.resolve()), "mcp", "--stdio", "--root", str(opt.base.resolve())]
    for name in ("candidate", "state", "policy", "forecast", "catalog"):
        command.extend(["--" + name, str(getattr(opt, name).resolve())])
    command.extend(["--runner", "rustc"])
    try:
        # Journal enregistré ligne par ligne avant l'analyse des réponses.
        with opt.out.open("w", encoding="utf-8", newline="\n") as transcript:
            summary = exercise(command, transcript)
        print(encode(summary))
    except Exception as exc:
        print(f"Échec MCP. {exc}. Journal demandé dans {opt.out}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
