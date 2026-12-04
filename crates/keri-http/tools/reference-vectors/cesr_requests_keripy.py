"""Generates and checks CESR-over-HTTP vectors from the pinned keripy.

Client side: records the requests keripy's ``httping.streamCESRRequests`` sends. Server side:
posts requests to keripy's ``indirecting.HttpEnd`` and records the status and queued stream.
Run from the repository root:

    uv sync --locked --project tools/reference-vectors
    DYLD_LIBRARY_PATH=/opt/homebrew/lib uv run --project tools/reference-vectors \\
        python tools/reference-vectors/cesr_requests_keripy.py --write   # or --check

``DYLD_LIBRARY_PATH`` is only needed where pysodium cannot find libsodium on its own.
"""

import json
import pathlib
import sys

import falcon
from falcon import testing
from hio.help import Hict

from keri import kering
from keri.app import httping, indirecting
from keri.core import eventing
from keri.core.coring import Diger, MtrDex
from keri.core.counting import Codens, Counter
from keri.core.signing import Signer
from keri.kering import Kinds, Protocols, Vrsn_2_0

from reference import REFERENCE_SHA, REFERENCE_VERSION

GENERATED_ON = "2026-12-03"
DESTINATION = "BFUOWBaJz-sB_6b-_u_P9W8hgBQ8Su9mAtN9cY2sVGiY"
REQUESTER_PATH = "/"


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


def witnessed():
    """An inception with witness signatures, then a witness's receipt of it."""
    key = signer(20)
    witnesses = [signer(21, transferable=False), signer(22, transferable=False)]
    icp = eventing.incept(keys=[key.verfer.qb64], ndigs=[digest(signer(23))], code=MtrDex.Blake3_256,
                          wits=[wit.verfer.qb64 for wit in witnesses], toad=2)
    wigers = [wit.sign(ser=icp.raw, index=index) for index, wit in enumerate(witnesses)]
    rct = eventing.receipt(pre=icp.pre, sn=0, said=icp.said)
    receipts = bytes(eventing.messagize(rct, cigars=[wit.sign(ser=icp.raw) for wit in witnesses]))
    return signed(icp, [key], wigers=wigers) + receipts


def many_keys(count, seed):
    keys = [signer(seed + offset) for offset in range(count)]
    icp = eventing.incept(keys=[key.verfer.qb64 for key in keys], code=MtrDex.Blake3_256)
    return signed(icp, keys)


def with_version(raw, version):
    """A JSON message whose 17-byte version string is replaced by one keripy's `versify` builds."""
    new = kering.versify(protocol=Protocols.keri, version=version, kind=Kinds.json, size=len(raw)).encode()
    return raw.replace(raw[6:23], new.ljust(17, b" "), 1)


class Recorder:
    """Stands in for hio's HTTP client, recording each request keripy asks it to send."""

    class Requester:
        path = REQUESTER_PATH

    def __init__(self):
        self.requester = Recorder.Requester()
        self.requests = []

    def request(self, method, path, headers, body):
        self.requests.append({
            "method": method,
            "path": path,
            "headers": [[name, header_text(value)] for name, value in headers.items()],
            "body_hex": bytes(body).hex(),
        })


def header_text(value):
    if isinstance(value, (bytes, bytearray)):
        return bytes(value).decode("ascii")
    return str(value)


def client_case(name, note, stream, path=None, extra=None):
    recorder = Recorder()
    headers = Hict(extra) if extra is not None else None
    error = None
    try:
        httping.streamCESRRequests(client=recorder, ims=bytearray(stream), dest=DESTINATION, path=path,
                                   headers=headers)
    except Exception as ex:  # keripy's outcome is what is recorded
        error = type(ex).__name__
    return {
        "name": name,
        "note": note,
        "stream_hex": stream.hex(),
        "path": path,
        "destination": DESTINATION,
        "extra_headers": [list(pair) for pair in extra] if extra is not None else [],
        "keripy": {"requests": recorder.requests, "error": error},
    }


def server_case(name, note, headers, body):
    """Posts one request to keripy's `HttpEnd` and records its status and the stream it queued."""
    end = indirecting.HttpEnd(rxbs=bytearray())
    app = falcon.App()
    app.add_route("/", end)
    # Called directly: falcon's test-client validator refuses keripy's 204 with a content type.
    environ = testing.create_environ(path="/", method="POST", headers=dict(headers), body=body)
    statuses = []
    b"".join(app(environ, lambda status, _headers, *_: statuses.append(status)))
    return {
        "name": name,
        "note": note,
        "headers": [list(pair) for pair in headers],
        "body_hex": body.hex(),
        "keripy": {"status": int(statuses[0].split()[0]), "stream_hex": bytes(end.rxbs).hex()},
    }


def main():
    stream, icp, first = three_messages()
    icp_message = signed(icp, first)
    clients = [
        client_case("three_messages",
                    "Inception, rotation and interaction, each with indexed signatures, become three requests.",
                    stream),
        client_case("three_messages_with_headers",
                    "Caller headers replace keripy's own in place, ignoring case, and new ones follow them.",
                    stream, path="/events",
                    extra=[("content-type", "application/json"), ("Signify-Resource", DESTINATION),
                           ("cesr-destination", "EAnother")]),
        client_case("witnessed_inception_and_receipt",
                    "An inception with witness signatures, then a receipt with non-transferable couples.",
                    witnessed()),
        client_case("message_without_attachments",
                    "A message with nothing attached is sent with an empty attachment header.",
                    bytes(icp.raw)),
        client_case("forty_signatures",
                    "An inception with forty keys and forty indexed signatures.",
                    many_keys(40, 100)),
        client_case("a_hundred_signatures",
                    "An inception with a hundred indexed signatures: an attachment header of about 9 KiB.",
                    many_keys(100, 100)),
        client_case("message_pack_message",
                    "A MessagePack message is sent as the body all the same.",
                    signed(eventing.incept(keys=[first[0].verfer.qb64], kind=Kinds.mgpk), [first[0]])),
        client_case("empty_stream", "keripy refuses an empty stream.", b""),
        client_case("leading_text_counter", "keripy refuses a stream that begins with a text counter.",
                    icp_message[icp.size:]),
        client_case("leading_binary_counter", "keripy refuses a stream that begins with a binary counter.",
                    bytes(Counter(Codens.ControllerIdxSigs, count=1).qb2) + icp_message),
        client_case("leading_annotation_byte",
                    "A stream that begins with a byte keripy's sniff calls annotation is not refused up front,"
                    " but the message then cannot be read.",
                    b"\n" + icp_message),
        client_case("shorter_than_a_version_string",
                    "A stream too short to hold a version string at its greatest offset.",
                    bytes(icp.raw[:28])),
        client_case("truncated_message", "A message shorter than its version string says.",
                    bytes(icp.raw[:-10])),
        client_case("truncated_second_message",
                    "keripy sends the first message, then fails on the second, which is cut short.",
                    icp_message + stream[len(icp_message):len(icp_message) + 100]),
        client_case("no_version_string", "A message with no version string within its first bytes.",
                    b'{"a":"' + b"x" * 40 + b'"}'),
        client_case("version_string_too_far",
                    "A version string that begins past the twelfth byte.",
                    b'{"abcdefghijkl":"' + bytes(icp.raw[6:23]) + b'"}'),
        client_case("unknown_protocol", "A version string naming a protocol keripy does not know.",
                    bytes(icp.raw).replace(b"KERI10JSON", b"XXXX10JSON", 1)),
        client_case("unknown_kind", "A version string naming a serialization keripy does not know.",
                    bytes(icp.raw).replace(b"KERI10JSON", b"KERI10YAML", 1)),
        client_case("cesr_kind", "A version string naming CESR, which is not a field map.",
                    bytes(icp.raw).replace(b"KERI10JSON", b"KERI10CESR", 1)),
        client_case("version_one_one", "A version 1.1 message, which keripy's Sadder refuses.",
                    bytes(icp.raw).replace(b"KERI10JSON", b"KERI11JSON", 1)),
        client_case("version_two_message", "A message with a version 2 version string.",
                    with_version(bytes(icp.raw), Vrsn_2_0)),
        client_case("message_not_json",
                    "A message whose version string is sound but whose bytes are not JSON.",
                    bytes(icp.raw[:-1]) + b"x"),
    ]

    posted = clients[0]["keripy"]["requests"]
    servers = []
    for index, request in enumerate(posted):
        servers.append(server_case(
            f"three_messages_{index}", "One request keripy's client built, posted back.",
            [pair for pair in request["headers"] if pair[0] != "Content-Length"],
            bytes.fromhex(request["body_hex"])))
    attachment = dict(posted[0]["headers"])["CESR-ATTACHMENT"]
    body = bytes.fromhex(posted[0]["body_hex"])
    cesr = ("Content-Type", "application/cesr+json")
    servers.extend([
        server_case("missing_content_type", "No content type.", [("CESR-ATTACHMENT", attachment)], body),
        server_case("json_content_type", "A plain JSON content type.",
                    [("Content-Type", "application/json"), ("CESR-ATTACHMENT", attachment)], body),
        server_case("content_type_with_parameter", "The CESR content type with a charset parameter.",
                    [("Content-Type", "application/cesr+json; charset=utf-8"), ("CESR-ATTACHMENT", attachment)],
                    body),
        server_case("content_type_in_capitals", "The CESR content type in capitals.",
                    [("Content-Type", "APPLICATION/CESR+JSON"), ("CESR-ATTACHMENT", attachment)], body),
        server_case("missing_attachment", "No attachment header.", [cesr], body),
        server_case("empty_attachment", "An empty attachment header.", [cesr, ("CESR-ATTACHMENT", "")], body),
        server_case("lowercase_attachment_name", "The attachment header named in lower case.",
                    [cesr, ("cesr-attachment", attachment)], body),
        server_case("body_not_json", "A body that is not JSON.", [cesr, ("CESR-ATTACHMENT", attachment)],
                    b"not json"),
        server_case("body_not_json_and_missing_attachment", "A body that is not JSON and no attachment header.",
                    [cesr], b"not json"),
        server_case("body_with_whitespace", "A body that is the same message with whitespace added.",
                    [cesr, ("CESR-ATTACHMENT", attachment)],
                    json.dumps(json.loads(body), indent=1).encode()),
    ])

    fixture = {
        "schema_version": 1,
        "upstream": "https://github.com/WebOfTrust/keripy.git",
        "reference_sha": REFERENCE_SHA,
        "reference_version": REFERENCE_VERSION,
        "generated_on": GENERATED_ON,
        "sources": ["src/keri/app/httping.py", "src/keri/app/indirecting.py", "src/keri/kering.py",
                    "src/keri/core/coring.py"],
        "requester_path": REQUESTER_PATH,
        "client": clients,
        "server": servers,
    }

    output = pathlib.Path(__file__).resolve().parents[2] / "fixtures" / "cesr-requests-keripy" / "v1.json"
    rendered = json.dumps(fixture, indent=2, ensure_ascii=False) + "\n"
    if "--check" in sys.argv:
        if output.read_text(encoding="utf-8") != rendered:
            raise SystemExit("cesr-requests-keripy fixture is stale; run with --write")
    elif "--write" in sys.argv:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(rendered, encoding="utf-8")
    else:
        sys.stdout.write(rendered)


if __name__ == "__main__":
    main()
