"""Run with python3 test_materials.py /path/to/backplane-step2glb."""
import json
import os
from pathlib import Path
import re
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
        part = Path(tmp) / "0000.glb"
        part.unlink()
        subprocess.run([tool, src, dest, "--parts", tmp], check=True, capture_output=True,
                       env=dict(os.environ, BACKPLANE_STEP_PROGRESSIVE="1"))
        assert not part.exists() and materials(dest) == result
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
        subprocess.run([tool, fixture, dest, "--parts", tmp], check=True, capture_output=True,
                       env=dict(os.environ, BACKPLANE_STEP_PROGRESSIVE="1"))
        assert (Path(tmp) / "0000.glb").exists()
        data = dest.read_bytes()
    size, = struct.unpack_from("<I", data, 12)
    model = json.loads(data[20:20+size])
    seen = {}
    for node in model["nodes"]:
        prim, = model["meshes"][node["mesh"]]["primitives"]
        seen[node["matrix"][12]] = rgba(model["materials"][prim["material"]])[3]
    assert seen == {0: 1, 20: 1, 40: 0.25, 60: 0.25}, seen


def many_cylinders(n):
    """One solid whose shell is n cylinders of radius 3, 20 mm apart: 3n faces, enough for the mesher to split it."""
    fixture = Path(__file__).resolve().parents[2] / "test/files/fixtures/mesh/cylinder_r3.step"
    head, data = fixture.read_text().split("DATA;", 1)
    data, end = data.rsplit("ENDSEC;", 1)
    shell = re.search(r"#(\d+)\s*=\s*CLOSED_SHELL\('',\(([^)]*)\)\);", data)
    faces = [int(f) for f in re.findall(r"#(\d+)", shell[2])]
    text = data.replace(shell[0], "")
    for i in range(1, n):
        def moved(m):
            x, y, z = m[2].split(",")
            return f"{m[1]}({float(x) + 20 * i},{y},{z})"
        copy = re.sub(r"(CARTESIAN_POINT\('[^']*',)\(([^,()]*,[^,()]*,[^,()]*)\)", moved, data.replace(shell[0], ""))
        # only the shape's own entities: a second product would be a second part
        keep = reachable(copy, faces)
        text += "".join(re.sub(r"#(\d+)", lambda m: f"#{int(m[1]) + 1000 * i}", e) + "\n" for e in keep)
    every = ",".join(f"#{f + 1000 * i}" for i in range(n) for f in faces)
    text += f"#{shell[1]}=CLOSED_SHELL('',({every}));\n"
    return head + "DATA;" + text + "ENDSEC;" + end


def reachable(data, roots):
    entity = {int(m[1]): m[0] for m in re.finditer(r"#(\d+)\s*=[^;]*;", data)}
    seen, todo = set(), list(roots)
    while todo:
        k = todo.pop()
        if k not in seen:
            seen.add(k)
            todo += [int(r) for r in re.findall(r"#(\d+)", entity[k].split("=", 1)[1])]
    return [entity[k] for k in sorted(seen)]


def shape(file):
    """Triangles, signed volume and B-rep faces of a GLB, which must have no open edge."""
    data = file.read_bytes()
    size, = struct.unpack_from("<I", data, 12)
    model, bin = json.loads(data[20:20+size]), data[28+size:]
    count, volume, faces, open_ = 0, 0.0, 0, {}
    for prim in model["meshes"][0]["primitives"]:
        def read(accessor, kind, width):
            a = model["accessors"][accessor]
            at = model["bufferViews"][a["bufferView"]]["byteOffset"]
            return struct.unpack_from(f"<{a['count'] * width}{kind}", bin, at)
        p, i = read(prim["attributes"]["POSITION"], "f", 3), read(prim["indices"], "I", 1)
        faces += len(prim["extras"]["faces"])
        for t in range(0, len(i), 3):
            corners = [p[3*v:3*v+3] for v in i[t:t+3]]
            for u, v in zip(corners, corners[1:] + corners[:1]):
                open_[u, v] = open_.get((u, v), 0) + 1
            (a, b, c), (d, e, f), (g, h, k) = corners
            volume += (a * (e*k - f*h) + b * (f*g - d*k) + c * (d*h - e*g)) / 6
        count += len(i) // 3
    assert all(open_.get((v, u)) == n for (u, v), n in open_.items()), "a crack between faces"
    return count, volume, faces


def check_split(tool):
    """A solid of many faces is healed and meshed in runs: no face lost or turned, and the same triangles as each part alone."""
    def run(text, *more):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "test.step"
            src.write_text(text)
            args = ["--linear", "0.002", "--relative", "--angular", "0.2", *more]
            subprocess.run([tool, src, src.with_suffix(".glb"), *args], check=True, capture_output=True)
            return shape(src.with_suffix(".glb"))
    n = 80
    one, one_volume, one_faces = run(many_cylinders(1), "--full")
    all_, volume, faces = run(many_cylinders(n), "--full")
    assert one_faces == 3 and faces == 3 * n, faces
    assert all_ == n * one, (all_, one)
    assert one_volume > 0 and abs(volume / (n * one_volume) - 1) < 1e-3, (volume, one_volume)
    # In a model 1.6 m long, a 6 mm cylinder needs fewer triangles; it keeps its faces and all but a little of its volume.
    seen, volume, faces = run(many_cylinders(n))
    assert faces == 3 * n and seen < all_ / 1.5, (seen, all_)
    assert abs(volume / (n * one_volume) - 1) < 0.03, volume
    # Zoomed in on the first: it is finer than at rest, the others as they were, and nothing is open between them.
    def zoomed(n, *box):
        return run(many_cylinders(n), "--fine", ",".join(map(str, box)), "--fine-linear", "0.001", "--fine-angular", "0.1")
    close, volume, faces = zoomed(n, -4, -4, -50, 4, 4, 50)
    assert faces == 3 * n and seen + 2 * seen / n < close < seen + 4 * one, (close, seen, one)
    # Only its side meets this box, its ends do not: still nothing open.
    assert seen <= zoomed(n, 2, -1, 4, 4, 1, 5)[0] <= close
    # Alone it fills the view, and is meshed as before.
    assert run(many_cylinders(1))[0] == one


if __name__ == "__main__":
    check(sys.argv[1])
    check_split(sys.argv[1])
    check_places(sys.argv[1])
    print("STEP materials, places and split solids passed")
