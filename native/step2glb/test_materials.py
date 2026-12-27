"""Run with python3 test_materials.py /path/to/backplane-step2glb."""
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile


def styled_cylinder(styles):
    # Add presentation data to the existing cylinder. #15 is the solid,
    # #17 the side, #105 and #109 the ends, and #113 the context.
    fixture = Path(__file__).resolve().parents[2] / "test/files/fixtures/mesh/cylinder_r3.step"
    text, end = fixture.read_text().rsplit("ENDSEC;", 1)
    for i, (target, transparency) in enumerate(styles):
        n = 200 + i * 10
        looks = f"#{n+3}"
        if transparency is not None:
            looks += f",#{n+5}"
            text += f"""#{n+4}=SURFACE_STYLE_TRANSPARENT({transparency});
#{n+5}=SURFACE_STYLE_RENDERING_WITH_PROPERTIES(.NORMAL_SHADING.,#{n},(#{n+4}));
"""
        text += f"""#{n}=COLOUR_RGB('',0.62,0.66,0.72);
#{n+1}=FILL_AREA_STYLE_COLOUR('',#{n});
#{n+2}=FILL_AREA_STYLE('',(#{n+1}));
#{n+3}=SURFACE_STYLE_FILL_AREA(#{n+2});
#{n+6}=SURFACE_SIDE_STYLE('',({looks}));
#{n+7}=SURFACE_STYLE_USAGE(.BOTH.,#{n+6});
#{n+8}=PRESENTATION_STYLE_ASSIGNMENT((#{n+7}));
#{n+9}=STYLED_ITEM('',(#{n+8}),#{target});
"""
    items = ",".join(f"#{209+i*10}" for i in range(len(styles)))
    if items:
        text += f"#500=MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({items}),#113);\n"
    return text + "ENDSEC;" + end


def materials(file):
    data = file.read_bytes()
    size, = struct.unpack_from("<I", data, 12)
    model = json.loads(data[20:20+size])
    mats = model["materials"]
    # Blood reads pairs of buffer views in material order.
    prims = model["meshes"][0]["primitives"]
    assert len(prims) == len(mats)
    assert len(model["bufferViews"]) == 2 * len(mats)
    for i, prim in enumerate(prims):
        assert prim["material"] == i
        assert model["accessors"][prim["attributes"]["POSITION"]]["bufferView"] == 2 * i
        assert model["accessors"][prim["indices"]]["bufferView"] == 2 * i + 1
    return mats


def convert(tool, styles):
    with tempfile.TemporaryDirectory() as tmp:
        src = Path(tmp) / "test.step"
        src.write_text(styled_cylinder(styles))
        dest = src.with_suffix(".glb")
        subprocess.run([tool, src, dest, "--parts", tmp], check=True, stdout=subprocess.PIPE)
        result = materials(dest)
        assert result == materials(Path(tmp) / "0000.glb")
        return result


def rgba(mat):
    return mat["pbrMetallicRoughness"]["baseColorFactor"]


def check(tool):
    plain, = convert(tool, [])
    opaque, = convert(tool, [(15, None)])
    assert plain["extras"] == {"backplaneUncolored": True}
    assert set(opaque) == {"pbrMetallicRoughness"}
    assert rgba(opaque)[3] == 1
    # The side has the same RGB as the fallback tint on the ends.
    mixed = convert(tool, [(17, None)])
    assert len(mixed) == 2 and plain in mixed and opaque in mixed

    glass, = convert(tool, [(15, 0.25)])
    assert rgba(glass)[3] == 0.75 and glass["alphaMode"] == "BLEND"
    split = convert(tool, [(15, None), (17, 0.25), (105, 0.75)])
    assert sorted(rgba(m)[3] for m in split) == [0.25, 0.75, 1]
    for mat in split:
        assert "extras" not in mat
        assert rgba(mat)[:3] == rgba(opaque)[:3]
        assert mat.get("alphaMode", "OPAQUE") == ("BLEND" if rgba(mat)[3] < 1 else "OPAQUE")


def check_places(tool):
    """One box in four places, of one RGB: two opaque, two of opacity 0.25. Equal parts are written once, but not across opacities."""
    fixture = Path(__file__).resolve().parents[2] / "test/files/fixtures/mesh/box_two_opacities.step"
    with tempfile.TemporaryDirectory() as tmp:
        dest = Path(tmp) / "out.glb"
        subprocess.run([tool, fixture, dest, "--parts", tmp], check=True, capture_output=True)
        data = dest.read_bytes()
    size, = struct.unpack_from("<I", data, 12)
    model = json.loads(data[20:20+size])
    seen = {}
    for node in model["nodes"]:
        prim, = model["meshes"][node["mesh"]]["primitives"]
        seen[node["matrix"][12]] = rgba(model["materials"][prim["material"]])[3]
    assert seen == {0: 1, 20: 1, 40: 0.25, 60: 0.25}, seen


if __name__ == "__main__":
    check(sys.argv[1])
    check_places(sys.argv[1])
    print("STEP materials passed for streamed and final GLBs")
