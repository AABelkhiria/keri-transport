"""Generates and checks vectors of how keripy's ``oobiing.Oobiery`` resolves OOBIs.

Drives keripy's ``Oobiery`` over a temporary ``Habery`` with canned HTTP responses and a scripted
clock, and records its tables, cues and what it handed on after each ``processFlows`` call. Run
from the repository root:

    uv sync --locked --project tools/reference-vectors
    DYLD_LIBRARY_PATH=/opt/homebrew/lib uv run --project tools/reference-vectors \\
        python tools/reference-vectors/oobiery_keripy.py --write   # or --check

``DYLD_LIBRARY_PATH`` is only needed where pysodium cannot find libsodium on its own.
"""

import contextlib
import dataclasses
import datetime
import io
import json
import pathlib
import sys
from collections import deque

from multidict import CIMultiDict

from keri.app import habbing, oobiing
from keri.core import eventing, scheming
from keri.core.coring import Diger, MtrDex
from keri.core.signing import Salter, Signer
from keri.db import basing
from keri.help import helping

from reference import REFERENCE_SHA, REFERENCE_VERSION

GENERATED_ON = "2026-12-03"
SALT = Salter(raw=b"0123456789abcdef").qb64
START = datetime.datetime(2026, 12, 3, tzinfo=datetime.timezone.utc)
HOST = "http://127.0.0.1:5642"
TABLES = ("oobis", "coobi", "eoobi", "roobi", "moobi")
# Steps after which keripy's parser is taken to wait for ever for more of a fixed stream.
PARSER_STEPS = 10_000
JSON_CESR = "application/json+cesr"


def at(seconds):
    """The scripted clock `seconds` after the start, as keripy writes it."""
    return (START + datetime.timedelta(seconds=seconds)).isoformat(timespec="microseconds")


class Clock:
    """Stands in for ``helping.nowUTC``."""

    def __init__(self):
        self.now = START

    def __call__(self):
        return self.now


CLOCK = Clock()
helping.nowUTC = CLOCK


def signer(seed, transferable=True):
    return Signer(raw=bytes([seed]) * 32, code=MtrDex.Ed25519_Seed, transferable=transferable)


def kel(seed):
    """An identifier's signed inception, and its prefix."""
    keys = [signer(seed)]
    icp = eventing.incept(keys=[key.verfer.qb64 for key in keys],
                          ndigs=[Diger(ser=signer(seed + 1).verfer.qb64b).qb64], code=MtrDex.Blake3_256)
    sigers = [key.sign(ser=icp.raw, index=index) for index, key in enumerate(keys)]
    return bytes(eventing.messagize(icp, sigers=sigers)), icp


STREAM, ICP = kel(1)
PRE = ICP.pre
_, OTHER_ICP = kel(3)
OTHER = OTHER_ICP.pre
WITNESS = signer(21, transferable=False).verfer.qb64
WITNESS2 = signer(22, transferable=False).verfer.qb64


def schema(title):
    return scheming.Schemer(sed={
        "$id": "",
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": title,
        "type": "object",
        "properties": {"a": {"type": "string"}},
    })


SCHEMA = schema("first")
SCHEMA2 = schema("second")
TAMPERED = bytes(SCHEMA.raw).replace(b'"first"', b'"third"')


def rpy(route, aid, urls):
    return bytes(eventing.reply(route=route, data=dict(aid=aid, urls=urls), stamp=at(0)).raw)


def ok(body, content_type=JSON_CESR, aid=None):
    return dict(status=200, content_type=content_type, aid=aid, body=body)


def status(code):
    return dict(status=code, content_type="text/plain", aid=None, body=b"")


UNREACHABLE = dict(unreachable=True)


def queued(url, alias=None, seconds=0):
    return dict(url=url, alias=alias, date=at(seconds))


def offered(url, response):
    if response.get("unreachable"):
        return dict(url=url, unreachable=True)
    return dict(url=url, status=response["status"], content_type=response["content_type"],
                aid=response["aid"], body_hex=bytes(response["body"]).hex())


class ParserStalled(Exception):
    """keripy's parser is still waiting for more of the stream, which never comes."""


class Client:
    """Stands in for hio's HTTP client."""

    def __init__(self):
        self.responses = deque()


class Clienter:
    """Stands in for keripy's ``Clienter``: each request is answered by the pass's canned response."""

    def __init__(self):
        self.responses = {}

    def request(self, method, url, body=None, headers=None):
        if method != "GET" or url not in self.responses:
            raise RuntimeError(f"no canned response for {method} {url}")
        client = Client()
        response = self.responses[url]
        if not response.get("unreachable"):
            fields = CIMultiDict()
            if response["content_type"] is not None:
                fields["Content-Type"] = response["content_type"]
            if response["aid"] is not None:
                fields["KERI-AID"] = response["aid"]
            client.responses.append(dict(status=response["status"], headers=fields,
                                         body=bytearray(response["body"])))
        return client

    def remove(self, client):
        pass


class Schemas:
    """Records, for each body keripy offers to ``Schemer``, whether it accepted it and its SAID."""

    Real = scheming.Schemer

    def __init__(self):
        self.seen = {}

    def __call__(self, raw=b"", **kwa):
        key = bytes(raw).hex()
        try:
            schemer = Schemas.Real(raw=raw, **kwa)
        except Exception:
            self.seen.setdefault(key, dict(body_hex=key, valid=False, said=None))
            raise
        self.seen.setdefault(key, dict(body_hex=key, valid=True, said=schemer.said))
        return schemer


def run(name, note, queue, passes):
    """Runs one scenario: queues `queue`, then one ``processFlows`` per pass."""
    schemas = Schemas()
    CLOCK.now = START
    recorded = []
    try:
        with habbing.openHby(name=f"oobiery-{name}", temp=True, salt=SALT) as hby:
            scheming.Schemer = schemas
            clienter = Clienter()
            oobiery = oobiing.Oobiery(hby=hby, clienter=clienter)
            seen = dict(parsed=[], contacts=[], pinned=[])
            update, pin = oobiery.org.update, hby.db.schema.pin

            def parsing(ims=None):
                # As ``Parser.parse``, but stops where it would loop for ever.
                seen["parsed"].append(bytes(ims).hex())
                parsator = oobiery.parser.allParsator(ims=ims)
                for _ in range(PARSER_STEPS):
                    try:
                        next(parsator)
                    except StopIteration:
                        return
                raise ParserStalled("keripy's parser never returns: it waits for more of the stream")

            def updating(pre, data):
                seen["contacts"].append(dict(pre=pre, alias=data.get("alias"), oobi=data.get("oobi")))
                return update(pre, data)

            def pinning(keys, val):
                seen["pinned"].extend(keys)
                return pin(keys=keys, val=val)

            oobiery.parser.parse, oobiery.org.update, hby.db.schema.pin = parsing, updating, pinning
            for item in queue:
                hby.db.oobis.put(keys=(item["url"],),
                                 val=basing.OobiRecord(oobialias=item["alias"], date=item["date"]))
            for seconds, later, responses in passes:
                CLOCK.now = START + datetime.timedelta(seconds=seconds)
                for item in later:
                    hby.db.oobis.put(keys=(item["url"],),
                                     val=basing.OobiRecord(oobialias=item["alias"], date=item["date"]))
                clienter.responses = dict(responses)
                for kind in seen.values():
                    kind.clear()
                error = None
                try:
                    # keripy prints what it refuses; the fixture records the outcome instead.
                    with contextlib.redirect_stdout(io.StringIO()):
                        oobiery.processFlows()
                except Exception as ex:
                    error = f"{type(ex).__name__}: {ex}"
                cues = []
                while oobiery.cues:
                    cue = oobiery.cues.popleft()
                    cues.append(dict(kin=cue["kin"], oobi=cue["oobi"]))
                tables = {table: {url: dataclasses.asdict(record)
                                  for (url,), record in getattr(hby.db, table).getItemIter()}
                          for table in TABLES}
                recorded.append({
                    "now": at(seconds),
                    "queued": later,
                    "responses": [offered(url, response) for url, response in responses],
                    "error": error,
                    "tables": tables,
                    "cues": cues,
                    "parsed_hex": list(seen["parsed"]),
                    "contacts": list(seen["contacts"]),
                    "schemas_pinned": list(seen["pinned"]),
                })
    finally:
        scheming.Schemer = Schemas.Real
    return {
        "name": name,
        "note": note,
        "queued": queue,
        "schemas": list(schemas.seen.values()),
        "passes": recorded,
    }


def single(name, note, url, response, alias=None):
    return run(name, note, [queued(url, alias)], [(0, [], [(url, response)])])


def main():
    role = f"{HOST}/oobi/{PRE}/witness/{WITNESS}"
    witnesses = f"{HOST}/oobi/{PRE}/witness"
    child1 = f"{HOST}/oobi/{PRE}/witness/{WITNESS}"
    child2 = f"{HOST}/oobi/{PRE}/witness/{WITNESS2}"
    data = f"{HOST}/oobi/{SCHEMA.said}"
    kel_answer = ok(STREAM, aid=PRE)
    both = [child1, child2]

    def multi(name, note, route, aid, urls, children, alias="Alice", url=witnesses):
        passes = [(0, [], [(url, ok(rpy(route, aid, urls), content_type="application/json"))])]
        if children:
            passes.append((0, [], children))
        return run(name, note, [queued(url, alias)], passes)

    scenarios = [
        single("role_resolved", "A role OOBI answered with a KEL and its AID.", role, kel_answer),
        single("role_resolved_with_alias", "A role OOBI queued with an alias.", role, kel_answer, alias="Alice"),
        single("role_resolved_with_name", "A role OOBI whose URL suggests an alias.", f"{role}?name=Alice",
               kel_answer),
        single("role_name_percent_encoded", "A suggested alias with spaces and percent-encoding.",
               f"{role}?name=Alice+B%C3%B6b%20%25&name=Carol", kel_answer),
        single("role_alias_over_name", "A queued alias wins over the suggested one.", f"{role}?name=Bob",
               kel_answer, alias="Alice"),
        single("role_uppercase_path", "The OOBI path in capitals.", f"{HOST}/OOBI/{PRE}/witness?name=Alice",
               kel_answer),
        single("role_aid_header_differs", "The KERI-AID header names another identifier than the URL.",
               f"{role}?name=Alice", ok(STREAM, aid=OTHER)),
        single("role_aid_header_empty", "An empty KERI-AID header.", f"{role}?name=Alice", ok(STREAM, aid="")),
        single("blind_resolved", "A blind OOBI answered with a KEL and its AID.", f"{HOST}/oobi?name=Alice",
               kel_answer),
        single("blind_without_aid", "A blind OOBI answered without a KERI-AID header: no contact.",
               f"{HOST}/oobi?name=Alice", ok(STREAM)),
        run("blind_uppercase_path", "The blind path in capitals matches no OOBI form: keripy leaves it queued.",
            [queued(f"{HOST}/OOBI")], [(0, [], [])]),
        single("well_known_resolved", "A well-known OOBI.", f"{HOST}/.well-known/keri/oobi/{PRE}?name=Alice",
               kel_answer),
        single("well_known_dot_wildcard",
               "keripy's well-known pattern leaves its dot unescaped, so any character matches there.",
               f"{HOST}/xwell-known/keri/oobi/{PRE}", kel_answer),
        run("not_found_then_resolved", "Not found, asked for again after the retry delay, then resolved.",
            [queued(role, "Alice")],
            [(0, [], [(role, status(404))]), (31, [], []), (31, [], [(role, kel_answer)])]),
        run("not_found_until_retries_exhausted", "Not found every time: keripy drops it after the last retry.",
            [queued(role, "Alice")],
            [(0, [], [(role, status(404))]), (31, [], []), (62, [], [(role, status(404))]),
             (93, [], [(role, status(404))]), (124, [], [(role, status(404))])]),
        run("unreachable", "No response ever arrives: keripy keeps it requested.", [queued(role)],
            [(0, [], [(role, UNREACHABLE)]), (31, [], [])]),
        single("server_error", "Status 500.", role, status(500)),
        single("unknown_content_type", "Status 200 with a content type that is not an OOBI's.", role,
               ok(STREAM, content_type="text/plain", aid=PRE)),
        single("missing_content_type", "Status 200 with no Content-Type: keripy raises and leaves it requested.",
               role, ok(STREAM, content_type=None, aid=PRE)),
        single("json_cesr_with_parameter",
               "The CESR content type with a parameter is read as JSON: keripy raises on the KEL.", role,
               ok(STREAM, content_type=f"{JSON_CESR}; charset=utf-8", aid=PRE)),
        single("cesr_not_parseable", "A body that is not CESR: keripy's parser drops it and the OOBI resolves.",
               f"{role}?name=Alice", ok(b"XYZ is not cesr", aid=PRE)),
        single("cesr_truncated", "A truncated KEL: keripy's parser waits for the rest for ever.", role,
               ok(STREAM[:-8], aid=PRE)),
        single("cesr_plain_json", "JSON with no KERI version: keripy's parser waits for more for ever.", role,
               ok(b'{"a":1}', aid=PRE)),
        single("cesr_empty", "An empty CESR body.", role, ok(b"", aid=PRE)),
        single("schema_resolved", "A data OOBI answered with the schema it names.", data,
               ok(SCHEMA.raw, content_type="application/schema+json")),
        single("schema_said_mismatch", "A data OOBI answered with another valid schema.", data,
               ok(SCHEMA2.raw, content_type="application/schema+json")),
        single("schema_tampered", "A schema whose $id is not its SAID.", data,
               ok(TAMPERED, content_type="application/schema+json")),
        single("schema_not_a_schema", "A schema OOBI answered with JSON that is not a schema.", data,
               ok(b'{"a":1}', content_type="application/schema+json")),
        single("schema_as_json", "The schema served as application/json: keripy resolves it without a cue.", data,
               ok(SCHEMA.raw, content_type="application/json")),
        single("schema_mismatch_as_json", "Another schema served as application/json: failed without a cue.", data,
               ok(SCHEMA2.raw, content_type="application/json")),
        single("schema_on_role_oobi", "A schema served to a role OOBI as application/json: failed without a cue.",
               role, ok(SCHEMA.raw, content_type="application/json")),
        single("schema_name_ignored", "A data OOBI's name parameter is not an alias.", f"{data}?name=Alice",
               ok(SCHEMA.raw, content_type="application/schema+json")),
        multi("multi_witness_resolved", "A multi-OOBI for witnesses whose OOBIs both resolve.", "/oobi/witness",
              PRE, both, [(child1, kel_answer), (child2, kel_answer)]),
        multi("multi_controller_resolved", "A multi-OOBI for controllers whose OOBIs both resolve.",
              "/oobi/controller", PRE, both, [(child1, kel_answer), (child2, kel_answer)]),
        multi("multi_child_fails", "A multi-OOBI one of whose OOBIs fails.", "/oobi/witness", PRE, both,
              [(child1, kel_answer), (child2, status(500))]),
        multi("multi_aid_mismatch", "A multi-OOBI for another identifier: keripy leaves it requested.",
              "/oobi/witness", OTHER, both, []),
        multi("multi_other_route", "A reply on another route.", "/oobi/mailbox", PRE, both, []),
        run("multi_empty_urls", "A multi-OOBI listing nothing: keripy resolves it and keeps it in moobi.",
            [queued(witnesses, "Alice")],
            [(0, [], [(witnesses, ok(rpy("/oobi/witness", PRE, []), content_type="application/json"))]),
             (0, [], [])]),
        multi("multi_lists_itself", "A multi-OOBI that lists itself: keripy asks for it again.", "/oobi/witness",
              PRE, [witnesses],
              [(witnesses, ok(rpy("/oobi/witness", PRE, [witnesses]), content_type="application/json"))]),
        multi("multi_on_blind_oobi", "A multi-OOBI on a blind OOBI has no identifier to match.",
              "/oobi/witness", PRE, both, [], url=f"{HOST}/oobi"),
        single("json_not_a_reply", "A KERI message that is not a reply, as application/json.", role,
               ok(bytes(ICP.raw), content_type="application/json")),
        single("json_not_keri", "JSON that is not a KERI message: keripy raises and leaves it requested.", role,
               ok(b'{"a":1}', content_type="application/json")),
        run("not_an_oobi", "A URL that matches no OOBI form: keripy leaves it queued.",
            [queued(f"{HOST}/contacts/{PRE}"), queued(f"{HOST}/oobi/{PRE}/")], [(0, [], [])]),
        single("non_http_scheme", "keripy asks for an OOBI of any scheme.", f"ftp://127.0.0.1:5642/oobi/{PRE}/witness",
               kel_answer),
        run("requeued_after_resolved", "Queued again after it resolved: keripy asks again and keeps the first record.",
            [queued(role)],
            [(0, [], [(role, kel_answer)]), (10, [queued(role, "Alice", 10)], [(role, kel_answer)])]),
        run("requeued_after_failed",
            "Queued again after it failed, then resolved: keripy cues it resolved but keeps it failed.",
            [queued(role)],
            [(0, [], [(role, status(500))]), (10, [queued(role, "Alice", 10)], [(role, kel_answer)])]),
    ]

    fixture = {
        "schema_version": 1,
        "upstream": "https://github.com/WebOfTrust/keripy.git",
        "reference_sha": REFERENCE_SHA,
        "reference_version": REFERENCE_VERSION,
        "generated_on": GENERATED_ON,
        "sources": ["src/keri/app/oobiing.py", "src/keri/end/ending.py", "src/keri/db/basing.py"],
        "retry_delay_seconds": oobiing.Oobiery.RetryDelay,
        "max_retries": oobiing.Oobiery.MaxRetries,
        "scenarios": scenarios,
    }

    output = pathlib.Path(__file__).resolve().parents[2] / "fixtures" / "oobiery-keripy" / "v1.json"
    rendered = json.dumps(fixture, indent=2, ensure_ascii=False) + "\n"
    if "--check" in sys.argv:
        if output.read_text(encoding="utf-8") != rendered:
            raise SystemExit("oobiery-keripy fixture is stale; run with --write")
    elif "--write" in sys.argv:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(rendered, encoding="utf-8")
    else:
        sys.stdout.write(rendered)


if __name__ == "__main__":
    main()
