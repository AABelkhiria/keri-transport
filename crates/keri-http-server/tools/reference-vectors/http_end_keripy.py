"""Generates and checks vectors of what keripy's ``indirecting.HttpEnd`` answers.

Sends requests to keripy's ``HttpEnd`` and records the status and the stream it queued for its
parser. Run from the repository root:

    uv sync --locked --project tools/reference-vectors
    DYLD_LIBRARY_PATH=/opt/homebrew/lib uv run --project tools/reference-vectors \\
        python tools/reference-vectors/http_end_keripy.py --write   # or --check

``DYLD_LIBRARY_PATH`` is only needed where pysodium cannot find libsodium on its own.
"""

import io
import json
import pathlib
import sys

import falcon
from falcon import testing

from keri.app import httping, indirecting
from keri.core import eventing
from keri.core.coring import Diger, MtrDex
from keri.core.signing import Signer

from reference import REFERENCE_SHA, REFERENCE_VERSION

GENERATED_ON = "2026-12-03"
DESTINATION = "BFUOWBaJz-sB_6b-_u_P9W8hgBQ8Su9mAtN9cY2sVGiY"
STAMP = "2026-12-03T00:00:00.000000+00:00"


def signer(seed, transferable=True):
    return Signer(raw=bytes([seed]) * 32, code=MtrDex.Ed25519_Seed, transferable=transferable)


def digest(key):
    return Diger(ser=key.verfer.qb64b).qb64


def signed(serder, keys, wigers=None):
    sigers = [key.sign(ser=serder.raw, index=index) for index, key in enumerate(keys)]
    return bytes(eventing.messagize(serder, sigers=sigers, wigers=wigers))


def three_messages():
    """Inception, rotation and interaction of one identifier, each with indexed signatures."""
    first = [signer(1), signer(2), signer(3)]
    second = [signer(4), signer(5), signer(6)]
    third = [signer(7), signer(8), signer(9)]
    icp = eventing.incept(keys=[key.verfer.qb64 for key in first],
                          ndigs=[digest(key) for key in second], code=MtrDex.Blake3_256)
    rot = eventing.rotate(pre=icp.pre, keys=[key.verfer.qb64 for key in second], dig=icp.said,
                          ndigs=[digest(key) for key in third], sn=1)
    ixn = eventing.interact(pre=icp.pre, dig=rot.said, sn=2)
    return signed(icp, first) + signed(rot, second) + signed(ixn, second), icp, first


def queried(route, pre, key):
    """A query on `route` about `pre`, signed by a non-transferable `key`."""
    qry = eventing.query(route=route, query={"i": pre, "src": DESTINATION}, stamp=STAMP)
    return bytes(eventing.messagize(qry, cigars=[key.sign(ser=qry.raw)]))


def receipted(icp):
    """A witness's receipt of `icp`."""
    witness = signer(21, transferable=False)
    rct = eventing.receipt(pre=icp.pre, sn=0, said=icp.said)
    return bytes(eventing.messagize(rct, cigars=[witness.sign(ser=icp.raw)]))


class Recorder:
    """Stands in for hio's HTTP client, recording each request keripy asks it to send."""

    class Requester:
        path = "/"

    def __init__(self):
        self.requester = Recorder.Requester()
        self.requests = []

    def request(self, method, path, headers, body):
        pairs = [(name, header_text(value)) for name, value in headers.items() if name != "Content-Length"]
        self.requests.append((pairs, bytes(body)))


def header_text(value):
    if isinstance(value, (bytes, bytearray)):
        return bytes(value).decode("ascii")
    return str(value)


def posted(stream):
    """The headers and body of each request keripy's client builds for `stream`."""
    recorder = Recorder()
    httping.streamCESRRequests(client=recorder, ims=bytearray(stream), dest=DESTINATION)
    return recorder.requests


def case(name, note, method, headers, body):
    """Sends one request to keripy's `HttpEnd` and records its status and the stream it queued."""
    end = indirecting.HttpEnd(rxbs=bytearray())
    app = falcon.App()
    app.add_route("/", end)
    # Called directly: falcon's test-client validator refuses keripy's 204 with a content type.
    environ = testing.create_environ(path="/", method=method, headers=list(headers), body=body,
                                      wsgierrors=io.StringIO())
    answered = []
    result = app(environ, lambda status, pairs, *_: answered.append((status, dict(pairs))))
    status, pairs = answered[0]
    # A mailbox query answers with an event stream that is never read here.
    if pairs.get("content-type") != "text/event-stream":
        b"".join(result)
    return {
        "name": name,
        "note": note,
        "method": method,
        "headers": [list(pair) for pair in headers],
        "body_hex": body.hex(),
        "status": int(status.split()[0]),
        "stream_hex": bytes(end.rxbs).hex(),
    }


def main():
    stream, icp, first = three_messages()
    requests = posted(stream)
    headers, body = requests[0]
    attachment = dict(headers)["CESR-ATTACHMENT"]
    cesr = ("Content-Type", "application/cesr+json")
    with_attachment = [cesr, ("CESR-ATTACHMENT", attachment)]
    witness = signer(30, transferable=False)

    def message(name, note, raw):
        (pairs, content), = posted(raw)
        return case(name, note, "POST", pairs, content)

    cases = [
        case(f"three_messages_{index}", "One request keripy's client built for a three-message stream.", "POST",
             pairs, content)
        for index, (pairs, content) in enumerate(requests)
    ]
    cases.extend([
        message("message_without_attachments", "A message with nothing attached, as keripy's client sends it.",
                bytes(icp.raw)),
        case("missing_content_type", "No content type.", "POST", [("CESR-ATTACHMENT", attachment)], body),
        case("json_content_type", "A plain JSON content type.", "POST",
             [("Content-Type", "application/json"), ("CESR-ATTACHMENT", attachment)], body),
        case("content_type_with_parameter", "The CESR content type with a charset parameter.", "POST",
             [("Content-Type", "application/cesr+json; charset=utf-8"), ("CESR-ATTACHMENT", attachment)], body),
        case("content_type_in_capitals", "The CESR content type in capitals.", "POST",
             [("Content-Type", "APPLICATION/CESR+JSON"), ("CESR-ATTACHMENT", attachment)], body),
        case("missing_attachment", "No attachment header.", "POST", [cesr], body),
        case("empty_attachment", "An empty attachment header.", "POST", [cesr, ("CESR-ATTACHMENT", "")], body),
        case("lowercase_attachment_name", "The attachment header named in lower case.", "POST",
             [cesr, ("cesr-attachment", attachment)], body),
        case("body_not_json", "A body that is not JSON.", "POST", with_attachment, b"not json"),
        case("body_not_json_and_missing_attachment", "A body that is not JSON and no attachment header.", "POST",
             [cesr], b"not json"),
        case("body_with_whitespace", "The same message with whitespace added; keripy serializes it again.",
             "POST", with_attachment, json.dumps(json.loads(body), indent=1).encode()),
        case("body_with_byte_order_mark", "The same message after a UTF-8 byte order mark, which keripy drops.",
             "POST", with_attachment, b"\xef\xbb\xbf" + body),
        case("json_not_a_message", "JSON that is not a KERI message: keripy fails before queuing it.", "POST",
             with_attachment, b'{"a":1}'),
        message("query_not_mailbox", "A query that is not a mailbox query.", queried("logs", icp.pre, witness)),
        message("mailbox_query", "A mailbox query: keripy answers with an event stream.",
                queried("mbx", icp.pre, witness)),
        message("receipt", "A receipt: keripy queues it but sets no status, so falcon answers 200.",
                receipted(icp)),
        case("put_three_messages", "A whole three-message stream.", "PUT", [cesr], stream),
        case("put_empty", "An empty body.", "PUT", [cesr], b""),
        case("put_not_cesr", "Bytes that are not CESR, queued as they are.", "PUT", [cesr], b"\x00\xffnot cesr"),
        case("put_without_content_type", "A stream with no content type.", "PUT", [], stream),
    ])

    fixture = {
        "schema_version": 1,
        "upstream": "https://github.com/WebOfTrust/keripy.git",
        "reference_sha": REFERENCE_SHA,
        "reference_version": REFERENCE_VERSION,
        "generated_on": GENERATED_ON,
        "sources": ["src/keri/app/indirecting.py", "src/keri/app/httping.py"],
        "cases": cases,
    }

    output = pathlib.Path(__file__).resolve().parents[2] / "fixtures" / "http-end-keripy" / "v1.json"
    rendered = json.dumps(fixture, indent=2, ensure_ascii=False) + "\n"
    if "--check" in sys.argv:
        if output.read_text(encoding="utf-8") != rendered:
            raise SystemExit("http-end-keripy fixture is stale; run with --write")
    elif "--write" in sys.argv:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(rendered, encoding="utf-8")
    else:
        sys.stdout.write(rendered)


if __name__ == "__main__":
    main()
