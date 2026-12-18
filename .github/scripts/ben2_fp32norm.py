"""Reproduce the audited BEN2 normalization change for one pinned ONNX export."""
import argparse
import hashlib
import mmap
from pathlib import Path
import struct
import tempfile


UPSTREAM = "22cea62108ff53b7ccc20f7a008bf30494228d84b1687f29ecbe76936a998101"
FP32NORM = "ef3a7961f4c4013a1fd1c9de39799143e76791e2b778e6a7a9dcc72bbc1af406"


def verify(data, expected):
    digest = hashlib.sha256(data).hexdigest()
    if digest != expected:
        raise ValueError(f"Unexpected BEN2 SHA-256 {digest}, expected {expected}")


def normalize(data):
    verify(data, UPSTREAM)
    # This is a fixed binary delta, scoped by both hashes. Leave all weights intact.
    # In this export the graph's protobuf length shrinks by 6 * 4 bytes.
    graph = data.index(b"\x3a\xba\xd8\xa6\x6a")
    data[graph + 1] -= 24
    for block in (1, 2, 3):
        prefix = f"/dec_blk{block}/norm1/".encode("ascii")
        # Cast.to: DOUBLE (11) -> FLOAT (1).
        tag = prefix + b'Cast"\x04Cast*\x09\n\x02to\x18'
        pos = data.index(tag) + len(tag)
        data[pos] = 1
        # Two scalar Constant nodes. Adjust the node, attribute, tensor and raw
        # payload lengths. These fields all have one-byte lengths in this export.
        for suffix in (b"Constant", b"Constant_1"):
            start = data.index(prefix + suffix + b"_output_0") - 4
            double = b'*\x18\n\x05value*\x0c\x10\x0bJ\x08'
            single = b'*\x14\n\x05value*\x08\x10\x01J\x04'
            attr = data.index(double, start)
            data[start + 1] -= 4
            raw = attr + len(double)
            value, = struct.unpack_from("<d", data, raw)
            data[attr:raw + 8] = single + struct.pack("<f", value)
    verify(data, FP32NORM)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path, nargs="?")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--verify-local", action="store_true",
                        help="Verify the default prepared model or identify an explicit custom model")
    action.add_argument("--verify-exe", action="store_true",
                        help="Check that the Cut executable embeds the prepared model")
    args = parser.parse_args()
    if not args.verify_local and args.output is None:
        parser.error("output is required for preparation or --verify-exe")
    if args.verify_local or args.verify_exe:
        default = Path(__file__).resolve().parents[2] / "models" / "BEN2_Base.onnx"
        with args.source.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if args.verify_exe or args.source.resolve() == default.resolve():
            if digest != FP32NORM:
                raise ValueError(f"Unexpected BEN2 SHA-256 {digest}, expected {FP32NORM}")
            label = f"BEN2 fp32norm {FP32NORM}"
        else:
            if not args.source.stat().st_size:
                parser.error("empty custom model")
            label = f"CUSTOM model {digest} (not the release model)"
        if args.output is None:
            print("Model:", label)
            return
        model = args.source.read_bytes()
        verify(model, digest)
        with args.output.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as exe:
            if exe.find(model) < 0:
                raise ValueError("Cut executable does not contain the selected model")
        print("Verified embedded", label)
        return
    if args.source.resolve() == args.output.resolve():
        parser.error("Use separate paths for upstream and prepared models")
    with args.source.open("rb") as stream:
        model = bytearray(args.source.stat().st_size)
        stream.readinto(model)
    normalize(model)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    tmp = tempfile.NamedTemporaryFile(dir=args.output.parent, delete=False)
    try:
        with tmp:
            tmp.write(model)
        with open(tmp.name, "rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != FP32NORM:
                raise ValueError("Written model verification failed")
        Path(tmp.name).replace(args.output)
    finally:
        Path(tmp.name).unlink(missing_ok=True)
    print("Prepared BEN2 fp32norm", FP32NORM)


if __name__ == "__main__":
    main()
