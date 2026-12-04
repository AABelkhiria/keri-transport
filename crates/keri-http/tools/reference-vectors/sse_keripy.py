"""Generates and checks server-sent event vectors from the pinned keripy and hio.

Records mailbox streams written by keripy's ``MailboxIterable``, plus edge cases, and what hio's
``EventSource`` reads from each. Run from the repository root:

    uv sync --locked --project tools/reference-vectors
    DYLD_LIBRARY_PATH=/opt/homebrew/lib uv run --project tools/reference-vectors \\
        python tools/reference-vectors/sse_keripy.py --write   # or --check

``DYLD_LIBRARY_PATH`` is only needed where pysodium cannot find libsodium on its own.
"""

import datetime
import importlib.metadata
import json
import pathlib
import sys

from hio.core.http import httping
from keri.app import habbing, indirecting, storing
from keri.core import signing
from keri.help import helping

from reference import REFERENCE_SHA, REFERENCE_VERSION

GENERATED_ON = "2026-12-03"
HIO_VERSION = "0.6.19"
STAMP = "2021-01-01T00:00:00.000000+00:00"
TOPICS = ("/receipt", "/replay", "/challenge")
BOM = "\ufeff"


def salt(seed):
    return signing.Salter(raw=bytes([seed]) * 16).qb64


def encode(stream):
    """A stream as a JSON string when it is UTF-8, as hexadecimal otherwise; either is lossless."""
    try:
        return {"stream": stream.decode("utf-8")}
    except UnicodeDecodeError:
        return {"stream_hex": stream.hex()}


def hio_read(chunks):
    """What hio's EventSource reports for `chunks`, then close, driven as keripy's client does."""
    source = httping.EventSource(raw=bytearray())
    error = None
    try:
        for chunk in chunks:
            source.raw.extend(chunk)
            source.parse()
        source.close()
        source.parse()
    except Exception as ex:  # recorded, not raised: some streams make hio fail
        error = type(ex).__name__
    return {
        "events": [{"id": event["id"], "name": event["name"], "data": event["data"]} for event in source.events],
        "last_event_id": source.leid,
        "retry": source.retry,
        "error": error,
    }


def case(name, description, stream, chunks=None):
    chunks = [stream] if chunks is None else chunks
    assert b"".join(chunks) == stream
    whole = hio_read([stream])
    record = {"name": name, "description": description, **encode(stream)}
    if len(chunks) > 1:
        record["chunks"] = [len(chunk) for chunk in chunks]
        written = hio_read(chunks)
        assert written == whole, f"{name}: hio reads the written chunks differently"
    record["hio"] = whole
    single = hio_read([stream[i:i + 1] for i in range(len(stream))])
    record["hio_byte_by_byte"] = single if single != whole else None
    return record


def mailbox_streams():
    """Mailbox bodies as keripy's MailboxIterable writes them, one chunk per call."""
    alice_hby = habbing.Habery(name="alice", temp=True, salt=salt(1))
    wit_hby = habbing.Habery(name="wit", temp=True, salt=salt(2))
    mbx = storing.Mailboxer(name="mbx", temp=True)
    try:
        alice = alice_hby.makeHab(name="alice", isith="1", icount=1)
        wit = wit_hby.makeHab(name="wit", transferable=False)
        icp = alice.kever.serder
        alice.interact(data=[{"i": wit.pre}])
        ixn = alice.kever.serder
        stored = {
            "/receipt": [wit.receipt(icp), wit.receipt(ixn)],
            "/replay": [alice.replay()],
            "/challenge": [
                alice.exchange(route="/challenge/response", payload=dict(i=alice.pre, words=words),
                               recipient=wit.pre, date=STAMP)
                for words in (["able", "baker", "charlie"], ["delta", "echo", "foxtrot"])
            ],
        }
        for topic in TOPICS:
            for msg in stored[topic]:
                mbx.storeMsg(topic=alice.pre + topic, msg=bytes(msg))

        streams = []
        for name, description, start in (
            ("mailbox_from_start", "Every stored message on three topics, from index 0 of each.",
             {topic: 0 for topic in TOPICS}),
            ("mailbox_resumed", "The same mailbox resumed after the first message of each topic.",
             {topic: 1 for topic in TOPICS}),
        ):
            iterable = iter(indirecting.MailboxIterable(mbx=mbx, pre=alice.pre, topics=dict(start), retry=5000))
            chunks = [bytes(next(iterable)) for _ in range(3)]  # retry preamble, stored messages, nothing new
            streams.append(case(name, description, b"".join(chunks), chunks))
        return streams
    finally:
        mbx.close(clear=True)
        alice_hby.close(clear=True)
        wit_hby.close(clear=True)


EDGE_CASES = [
    ("lf", "Fields ended by LF.", b"id: 1\nevent: /receipt\ndata: hello\n\n"),
    ("crlf", "Fields ended by CRLF.", b"id: 1\r\nevent: /receipt\r\ndata: a\r\ndata: b\r\n\r\n"),
    ("cr", "Fields ended by CR.", b"id: 1\revent: /receipt\rdata: a\rdata: b\r\r"),
    ("trailing_cr", "A stream ending in the CR that ends the event.", b"data: x\r\r"),
    ("retry_preamble_only", "keripy's preamble alone: a retry, no event.", b"retry: 5000\n\n"),
    ("bom_before_retry", "A BOM before the first field: hio keeps it in the field name.",
     BOM.encode() + b"retry: 2000\ndata: x\n\n"),
    ("bom_before_data", "A BOM before the first data field.", BOM.encode() + b"data: x\n\ndata: y\n\n"),
    ("bom_alone_on_first_line", "A BOM alone on the first line.", BOM.encode() + b"\ndata: x\n\n"),
    ("bom_mid_stream", "A BOM at the start of a later line.", b"data: x\n\n" + BOM.encode() + b"data: y\n\n"),
    ("comments", "Comment lines, empty or not, between and inside events.",
     b": keep-alive\n:\ndata: x\n: mid\ndata: y\n\n"),
    ("comment_not_utf8", "A comment that is not UTF-8.", b":\xff\xfe\ndata: x\n\n"),
    ("multi_line_data", "Several data fields joined with LF, one leading space dropped from each.",
     b"data: a\ndata:\ndata:  b\n\n"),
    ("no_space_after_colon", "Values with no space, and with two, after the colon.", b"data:x\ndata:  y\n\n"),
    ("colons_in_value", "Only the first colon separates field and value.", b"data: a:b: c\n\n"),
    ("missing_final_blank_line", "The last event has no blank line after it.", b"data: one\n\ndata: two\n"),
    ("unterminated_last_line", "The last line has no line end.", b"data: one\n\nid: 9\ndata: two"),
    ("field_without_colon", "Fields with no colon have empty values.", b"event\nid\ndata\ndata\n\n"),
    ("data_without_colon_alone", "One empty data value is no data.", b"data\n\n"),
    ("empty_data", "An empty data value, with and without a space, is not dispatched.",
     b"data:\n\ndata: \n\nid: 4\ndata: x\n\n"),
    ("id_carried_over", "An id holds for later events until replaced; an empty id replaces it.",
     b"id: 7\ndata: a\n\ndata: b\n\nid:\ndata: c\n\n"),
    ("id_without_data", "An id in an event that is not dispatched still sets the last event id.",
     b"id: 3\n\ndata: x\n\n"),
    ("id_with_nul", "An id holding NUL.", b"id: a\x00b\ndata: x\n\n"),
    ("event_name_reset", "The event name does not carry over to the next event.",
     b"event: /a\n\ndata: x\n\nevent: /b\ndata: y\n\n"),
    ("unknown_fields", "Unknown fields, and field names in another case, are ignored.",
     b"foo: bar\nData: x\nDATA: x\ndata: y\n\n"),
    ("retry_kept_after_bad", "A bad retry leaves the last good one.", b"retry: 300\nretry: abc\ndata: x\n\n"),
    ("retry_without_event", "A retry in an event that is not dispatched still applies.", b"retry: 250\n\n"),
    ("retry_without_colon", "A retry field with no value.", b"retry: 100\nretry\ndata: x\n\n"),
    ("data_not_utf8", "A data value that is not UTF-8 stops the stream.",
     b"data: ok\n\ndata: \xff\n\ndata: after\n\n"),
    ("unknown_field_not_utf8", "An unknown field that is not UTF-8 stops the stream.",
     b"data: ok\n\nx\xc3: y\ndata: after\n\n"),
    ("split_bom_not_utf8", "Part of a BOM is not UTF-8.", b"\xef\xbbdata: x\n\n"),
    ("utf8_values", "Multi-byte UTF-8 in names and data.", "event: /t\u00e9\ndata: \u00e9\u4e2d\U0001f600\n\n".encode()),
    ("empty_stream", "No bytes at all.", b""),
    ("blank_lines_only", "Blank lines and nothing else.", b"\n\n\n"),
    ("mixed_line_ends", "LF lines then a CRLF: hio looks for CRLF anywhere first.", b"data: a\ndata: b\r\n\r\n"),
    ("cr_inside_lf_stream", "A CR inside an LF-ended line.", b"data: a\rb\n\n"),
    ("lf_then_cr", "An LF-ended line, then CR-ended lines.", b"data: a\ndata: b\r\r"),
    ("line_over_hio_limit", "One data line longer than hio's 65536-byte line limit.",
     b"data: " + b"A" * 65536 + b"\n\n"),
]

# Each value follows a valid retry of 100, so a value hio refuses leaves 100.
RETRY_VALUES = [
    ("spaces", " 42 "), ("plus", "+7"), ("leading_zeros", "007"), ("underscore", "5_000"),
    ("vertical_tab_and_form_feed", "\x0b9\x0c"), ("unit_separator", "9\x1f"),
    ("unit_separator_with_unicode_space", "\x1f9　"),("unicode_spaces", "\u00a012\u3000"), ("minus_zero", "-0"),
    ("u64_max", "18446744073709551615"),
    ("trailing_letter", "12x"), ("fraction", "1.5"), ("empty", ""), ("hex", "0x10"), ("exponent", "1e3"),
    ("leading_underscore", "_5"), ("trailing_underscore", "5_"), ("double_underscore", "5__0"),
    ("sign_then_underscore", "+_5"), ("sign_then_space", "+ 5"), ("double_sign", "++5"),
    ("negative", "-5"), ("arabic_indic_digits", "\u0665\u0660"), ("over_u64", "18446744073709551616"),
]


def retry_cases():
    return [case(f"retry_{label}", f"A retry value of {value!r}.", f"retry: 100\nretry: {value}\ndata: x\n\n".encode())
            for label, value in RETRY_VALUES]


def main():
    helping.nowIso8601 = lambda: STAMP
    helping.nowUTC = lambda: datetime.datetime(2021, 1, 1, tzinfo=datetime.timezone.utc)
    hio_version = importlib.metadata.version("hio")
    if hio_version != HIO_VERSION:
        raise SystemExit(f"expected hio {HIO_VERSION}, found {hio_version}")

    cases = mailbox_streams() + [case(name, description, stream) for name, description, stream in EDGE_CASES]
    cases += retry_cases()
    fixture = {
        "schema_version": 1,
        "upstream": "https://github.com/WebOfTrust/keripy.git",
        "reference_sha": REFERENCE_SHA,
        "reference_version": REFERENCE_VERSION,
        "hio_version": hio_version,
        "generated_on": GENERATED_ON,
        "sources": ["src/keri/app/indirecting.py", "hio/core/http/httping.py"],
        "cases": cases,
    }

    output = pathlib.Path(__file__).resolve().parents[2] / "fixtures" / "sse-keripy" / "v1.json"
    rendered = json.dumps(fixture, indent=2, ensure_ascii=False) + "\n"
    if "--check" in sys.argv:
        if output.read_text(encoding="utf-8") != rendered:
            raise SystemExit("sse-keripy fixture is stale; run with --write")
    elif "--write" in sys.argv:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(rendered, encoding="utf-8")
    else:
        sys.stdout.write(rendered)


if __name__ == "__main__":
    main()
