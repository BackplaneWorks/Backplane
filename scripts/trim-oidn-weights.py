"""Zero unused TZA archives in the bundled OIDN 2.5.1 core, preserving addresses."""
import hashlib
from pathlib import Path
import struct
import sys

# From nm -DCS on the pinned Linux core (oidn::blobs::weights, address order).
# All three SDKs have identical 64-byte aligned archives in the same order.
# Mach-O also has symbols, PE does not. Verify every range by content everywhere.
WEIGHTS = {
    "rt_alb": (1830792, "752c9a8d57884d660ae375a7c853cad8a44f77d559bb282f0ef39f8e758601a4"),
    "rt_alb_large": (7684615, "a8efbe6eed511f41c8f5ff9145923214cefb0703cf91a3b00a1dc131ade1600a"),
    "rt_hdr": (1830792, "a097e8fe9b1ba71ec43cde3e6df3fcf54fa4f8f2f4dd41eac01d0a76a16261e3"),
    "rt_hdr_small": (634568, "c9171947f2bceb4367725b7a0d5b4e0d663ac44108386af42f1b49e4361952e7"),
    "rt_hdr_alb": (1835976, "a8e4fbbd3a794e0098f88e23882faf5459840bda5b0ff39f22bcaaf2cfd03b5a"),
    "rt_hdr_alb_small": (638024, "1f3839dfc949e969bc5ad4d600e85bfa96187e0cb5ffee2f4715c791e6221fba"),
    "rt_hdr_alb_nrm": (1841160, "e586ef2ff48d7fbb7611986405220ed8fc5c13ca79bfc40be4dc742fbf959e1a"),
    "rt_hdr_alb_nrm_small": (641480, "980ea307e7825cae23ed8b1addf8de62ece84b61094795a5631ebf1c91b2e1a7"),
    "rt_hdr_calb_cnrm": (1841160, "d0057057bd76c64e3e67b449728ef8f4fd2f11ccfb74c1e59b9d50dafd50ee0e"),
    "rt_hdr_calb_cnrm_small": (641480, "a6c43bfdbff01bdd8a9c777e139720f9e58b872a50c8db07079bddd007482dc5"),
    "rt_hdr_calb_cnrm_large": (7698439, "08130cdc4f33b7a513d0073757f089ac830f900613bb5bad72ca42c52b934465"),
    "rt_ldr": (1830792, "ad35b8fe765d453ade41861e90ee1da66e0b5fe35136de7763b64098a682e3ab"),
    "rt_ldr_small": (634568, "d50ad6ca693ec8f2bdfac5d4657c4cb7c0763b20a9768e66f0402a00046b704c"),
    "rt_ldr_alb": (1835976, "d7402ccf5dc632bb2a6b14917f0bc143315765e29dd2227533ce3e75546d0e4c"),
    "rt_ldr_alb_small": (638024, "1deb0b14b52368140e92cdff59469e37ff2922cda78d0872aa0a78234b879fb1"),
    "rt_ldr_alb_nrm": (1841160, "eae7f05c02ed49c0b267454818013736a0bdd90483dae2ffd7a120acff87cc0b"),
    "rt_ldr_alb_nrm_small": (641480, "919609e048fe78fa1d60afe562f10daf1552872542f6eda6703d48e1c99426f1"),
    "rt_ldr_calb_cnrm": (1841160, "165d86fe5d13de1f623d45eb9cdd2202d4b8a0e1500b136c464739020cf8f4ce"),
    "rt_ldr_calb_cnrm_small": (641480, "3777cc3446e9cee4cfc0f577b717068466bc72d8a344748a01266882dd7a398a"),
    "rt_nrm": (1830792, "fb8f7f5571332b602406f88a0b570d809dd3c06aebb530f5d048828f57490bc7"),
    "rt_nrm_large": (7684615, "8ac7705ec5ac303116b40ad2f0880cd741ed1f4280828bf2f18f7635c3377257"),
    "rtlightmap_hdr": (1830792, "5f9757cb6a3d6c966cbd50dcd0cbffef88fe78f80cb7bf45ca99bcbd4ff1292d"),
    "rtlightmap_dir": (1830792, "3fa8be25ea8ef4db87d2db5b85df63cfb251ca736d1075b787c56a6cc9c8541c"),
}
KEEP = {"rt_hdr_calb_cnrm", "rt_hdr_calb_cnrm_small", "rt_hdr_calb_cnrm_large"}
MAGIC = b"\xd7A\x02\x00"


def tza_size(blob):
    # TZA v2 ends with a tensor table after the payload.
    table, = struct.unpack_from("<Q", blob, 4)
    count, = struct.unpack_from("<I", blob, table)
    pos = table + 4
    for _ in range(count):
        length, = struct.unpack_from("<H", blob, pos)
        pos += 2 + length
        rank = blob[pos]
        pos += 1 + rank * 5 + 1 + 8  # rank, dimensions, layout, type, data offset
    return pos


def strip_certificate(data, weights_end, already_trimmed):
    # PE32+ security directory uses a file offset. Only discard a terminal
    # WIN_CERTIFICATE. The release workflow signs executables, not this DLL.
    pe, = struct.unpack_from("<I", data, 60)
    opt = pe + 24
    if data[pe:pe+4] != b"PE\0\0" or data[opt:opt+2] != b"\x0b\x02":
        raise ValueError("expected PE32+")
    security = opt + 112 + 4 * 8
    start, size = struct.unpack_from("<II", data, security)
    if already_trimmed:
        if start or size:
            raise ValueError("trimmed DLL still has a certificate")
        return
    if (start < weights_end or size < 8 or start + size != len(data)
            or struct.unpack_from("<IHH", data, start) != (size, 0x200, 2)):
        raise ValueError("unexpected OIDN certificate table")
    del data[start:]
    struct.pack_into("<II", data, security, 0, 0)
    struct.pack_into("<I", data, opt + 64, 0)  # optional checksum is stale too


def trim(data):
    # First archive in each pinned core. Fixed positions also let us verify
    # all twenty zero ranges on repeat runs, including after Mac signing.
    if data.startswith(b"\x7fELF"):
        pos = 0x49C40
    elif data.startswith(b"\xcf\xfa\xed\xfe"):
        pos = 0x39200
    elif data.startswith(b"MZ"):
        pos = 0x3A800
    else:
        raise ValueError("unknown OIDN core format")

    count = data.count(MAGIC)
    if len(WEIGHTS) != 23 or len(KEEP) != 3 or not KEEP <= WEIGHTS.keys() or count not in (23, 3):
        raise ValueError("expected exactly 23 OIDN weights or the three retained weights")
    for name, (size, digest) in WEIGHTS.items():
        end = pos + size
        blob = data[pos:end]
        if count == 3 and name not in KEEP:
            if blob != bytes(size):
                raise ValueError(f"incomplete trim at {name}")
        else:
            if (not blob.startswith(MAGIC) or hashlib.sha256(blob).hexdigest() != digest
                    or tza_size(blob) != size):
                raise ValueError(f"unexpected OIDN weights at {name}")
            if name not in KEEP:
                data[pos:end] = bytes(size)
        pos = (end + 63) & ~63
    if data.startswith(b"MZ"):
        strip_certificate(data, end, count == 3)
    return count == 23


def main(core):
    if core.is_symlink() or core.stat().st_nlink != 1:
        raise ValueError("expected a private copy of the OIDN core")
    data = bytearray(core.read_bytes())
    if trim(data):
        core.write_bytes(data)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
