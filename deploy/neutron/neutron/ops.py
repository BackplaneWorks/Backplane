"""The batch-edit operations: one signature line each, used for checking arguments, for `nt.<op>(...)` and by the planner."""
from __future__ import annotations

import ast as pyast
from dataclasses import dataclass, field
from typing import Any

REQUIRED = object()


@dataclass(frozen=True)
class Op:
    name: str
    sig: str
    desc: str
    tags: str
    params: dict[str, Any] = field(hash=False)

    @property
    def required(self) -> list[str]:
        return [k for k, v in self.params.items() if v is REQUIRED]


def _op(sig: str, desc: str, tags: str = "") -> Op:
    """`name(a, b=1)` -> an Op. `=None` marks an optional argument without a fixed default."""
    call = pyast.parse(f"def {sig}: pass").body[0]
    assert isinstance(call, pyast.FunctionDef)
    a = call.args
    names = [x.arg for x in a.args]
    params: dict[str, Any] = {n: REQUIRED for n in names}
    for n, d in zip(names[len(names) - len(a.defaults):], a.defaults):
        params[n] = pyast.literal_eval(d)
    return Op(call.name, sig, desc, tags, params)


def _table(*ops: Op) -> dict[str, Op]:
    return {o.name: o for o in ops}


PCB_OPS = _table(
    _op("place_footprint(ref, x, y, rot=None, side=None, fp_id=None, value=None, pad_nets=None, ref_at=None, hide_value=False)",
        "Move a footprint, or add it when fp_id 'Lib:Name' is given (pad_nets={'1': 'GND'}). side 'F' or 'B'. ref_at=[dx, dy, rot] puts its label relative to the part.", "place move add part component rotate flip"),
    _op("place_pad(ref, pad, x, y, rot=None)", "Move a footprint so that one of its pads lands exactly on x, y.", "place align pad snap"),
    _op("place_constraint(mode, refs, x=None, y=None, start_x=None, start_y=None, pitch=None, rot=None, anchor=None, anchor_pad=None, dx=0, dy=0, x0=None, y0=None, cols=None, pitch_x=None, pitch_y=None)",
        "Arrange parts. mode: align_x, align_y, distribute_x, distribute_y, relative (to anchor/anchor_pad), grid.", "place align distribute grid relative row column array"),
    _op("route_track(net, pts, layer='F.Cu', width=0.15, first='straight', auto_45=True, allow_sharp=False, allow_arbitrary=False)",
        "Draw a 45-degree track. A point is [x, y] or a pad 'U1.5'.", "route track trace wire connect copper"),
    _op("route_diffpair(net_p, net_n, pts, layer='F.Cu', width=0.15, gap=0.15, first='straight', start_p=None, start_n=None, end_p=None, end_n=None, match_length=True, skew_tol_mm=0.15, meander_amp=0.5, force=False)",
        "Route a differential pair along a centre line, length matched. Ends are pads 'U1.5' or [x, y]. Names what it would touch instead of drawing over it, unless force=True.", "route differential pair usb ethernet lvds impedance skew"),
    _op("route_bus(nets, pts, layer='F.Cu', width=0.127, pitch=0.28, first='straight', match_length=False, skew_tol_mm=0.25, meander_amp=0.4)",
        "Route parallel lanes at one pitch along a centre line.", "route bus parallel lanes"),
    _op("route_bundle(nets, pts, layer='B.Cu', width=0.14, clearance=0.14, pitch=None, miter_mm=1.6, first='straight', start_pads=None, end_pads=None, stagger_vias=False, via_size=0.4, via_drill=0.2, match_length=False, skew_tol_mm=0.25, meander_amp=0.4, clear_existing=False, clear_layers=None)",
        "Tight ribbon of tracks with concentric miters, optional staggered via fan-out.", "route bundle bus ribbon parallel rgmii scrunch concentric stagger"),
    _op("route_guided(net, from_pad=None, to_pad=None, start=None, end=None, width=0.14, clearance=0.132, layers=None, start_layers=None, end_layers=None, corridor=None, grid=0.45, via_size=0.4, via_drill=0.2, via_cost=14.0, bend_cost=1.2, max_expansions=40000, pours='auto', via_in_pad=False, skip_if_blocked=False)",
        "Route one net round obstacles from 'U1.5' to 'R2.1', inside corridor [x0, y0, x1, y1] if given. pours: auto (cut a pour only if there is no other way), avoid, cut. A failure names the closest point and what blocks it.", "route autoroute obstacle guided path maze"),
    _op("clear_routing(net=None, types=None)", "Delete tracks and vias of one net, or of all nets. types: segment, arc, via, zone.", "delete remove clear unroute rip up"),
    _op("add_via(net, x, y, size=0.45, drill=0.2, layers=None)", "Add one via.", "via drill hole"),
    _op("stub_via(ref, pad, net=None, dir='N', dist=0.75, width=0.2, size=0.45, drill=0.2, layer=None, clearance=0.2, radii=None, prefer_dirs=None, skip_if_blocked=False)",
        "Short track from a pad to a via. dir N/S/E/W/NE/NW/SE/SW, or AUTO to find a clear spot.", "via fanout stub escape decoupling ground pad"),
    _op("via_stitch(x0, y0, x1, y1, net='GND', pitch=3.0, size=0.45, drill=0.2, stagger=True, skip_collisions=True, clearance=0.25)",
        "Staggered grid of stitching vias in a rectangle, skipping occupied spots.", "via stitch stitching ground plane grid thermal"),
    _op("via_fence(pts, net='GND', offset=0.9, pitch=2.0, size=0.45, drill=0.2, sides=[-1, 1])", "Rows of vias on both sides of a path.", "via fence shield guard"),
    _op("stagger_vias(offset_mm=0.4, clearance_mm=0.15, min_run=6, nets=None)", "Break up straight rows of vias that would slot a plane.", "via stagger row slot plane"),
    _op("add_zone(net, layer, pts, priority=0, clearance=0.2, min_thickness=0.2, name='', thermal='thru_hole_only', thermal_gap=0.25, thermal_bridge=0.3, replace=False)",
        "Add a copper pour outline, then fill all with nt.fill_zones(). thermal: thru_hole_only, all, solid, none. replace=True swaps the pour of this name.", "zone pour plane polygon copper fill ground"),
    _op("remove_zone(name)", "Delete the zones with this name.", "zone delete remove pour"),
    _op("add_keepout(pts, layers=None, layer=None, name='keepout', no_tracks=True, no_vias=True, no_pour=True, no_pads=False, no_footprints=False)",
        "Add a keepout area.", "keepout void forbid antenna moat isolation"),
    _op("add_teardrops(nets=None, layers=None, length_ratio=0.5, max_length_mm=1.0, width_ratio=1.0, max_width_mm=2.0, clearance_mm=None, replace=True)",
        "Widen tracks where they enter pads and vias, skipping any that would crowd other copper. The clearance is the project's strictest unless given.", "teardrop pad via strengthen annular"),
    _op("set_outline(width, height, x0=20.0, y0=20.0, radius=2.0, radii=None, line_width=0.1, replace=True, match_mounting_holes=False, max_inset_mm=15.0, min_radius_mm=0.5, max_asymmetry_mm=0.75, uniform=False)",
        "Rounded-rectangle board outline.", "outline board edge cuts size shape corner"),
    _op("match_corner_radii(max_inset_mm=15.0, default_radius_mm=2.0, min_radius_mm=0.5, max_asymmetry_mm=0.75, uniform=False, line_width=0.1)",
        "Make each board corner concentric with its mounting hole.", "corner radius mounting hole outline"),
    _op("set_stackup(preset=None, layers=None, thickness_mm=None, soldermask_color=None, silkscreen_color=None, copper_finish=None)",
        "Set the stackup. Presets: JLC04161H-7628, JLC04161H-7628-2oz, JLC04161H-3313, JLC06161H-3313.", "stackup layers jlcpcb thickness dielectric"),
    _op("set_board_colors(soldermask_color=None, silkscreen_color=None, copper_finish=None)", "Set mask and silkscreen colours and the copper finish.", "colour color soldermask silkscreen enig finish"),
    _op("add_text(text, x, y, layer='F.SilkS', size=1.0, thickness=0.15, rot=0, justify=None, tag=None)", "Add board text. With a tag, a later call with that tag changes this text instead of adding one.", "board text silkscreen label title"),
    _op("tidy_silkscreen(small_size_mm=0.6, small_thickness_mm=0.12, large_size_mm=0.85, large_thickness_mm=0.15, hide_crowded=False, tidy_board_text=True, refs=None, overflow_to_fab=False)",
        "Move reference labels off pads, holes, edges and each other, never nearer to another part than to their own. overflow_to_fab=True moves those without a free spot to the Fab layer. Names every label it could not place.", "silkscreen labels refdes overlap tidy fab"),
    _op("beautify_routing(prune_stubs=True, prune_vias=True, fix_non_45=True, compact_bundles=True, bundle_pitch_mm=0.3, miter_corners=True, min_miter_mm=1.2, max_miter_mm=2.4, clearance_mm=0.135, layers=None, nets=None)",
        "Remove dangling stubs and turn sharp corners into wide 45-degree miters.", "beautify cleanup miter chamfer stub dangling sharp bend"),
    _op("copper_thieving(layers=None, square_mm=0.9, pitch_mm=1.4, clearance_mm=1.2, high_speed_clearance_mm=1.8, isolation_clearance_mm=2.0, edge_clearance_mm=1.0, exclude_refs=None, exclude_rects=None, exclude_margin_mm=2.5, high_speed_nets=None, replace=True)",
        "Balance outer copper with a grid of small squares.", "thieving copper balance dots grid"),
)

SCH_OPS = _table(
    _op("add_symbol(ref, lib_id, x, y, rot=0, value=None, footprint='', datasheet='', fields=None, unit=1, mirror=None, dnp=False, uuid=None, allow_duplicate=False)",
        "Place a symbol 'Lib:Name' (fields={'MPN': '...'}). A ref that is on the sheet already is moved and changed, and its stubs go with it.", "schematic symbol part add place move"),
    _op("update_symbol(ref, value=None, footprint=None, datasheet=None, fields=None, dnp=None)", "Change a symbol's value, footprint or fields.", "schematic edit value footprint field mpn bom"),
    _op("remove_symbol(ref)", "Delete a symbol.", "schematic delete remove"),
    _op("connect_pin(ref, pins=None, pin=None, net=None, stub=2.54, label_kind='local')",
        "Give pins their nets with a stub and label: pins={'1': 'GND', 'EN': 'EN', '7': None}. None or 'NC' marks a pin as not connected. By number, or by name for every pin of that name. Again on the same pin: replaced.", "schematic pin net label connect wire no connect nc"),
    _op("rewire_pin(ref, pins=None, pin=None, net=None, stub=2.54)", "Change the net label already on a pin.", "schematic pin net change rename"),
    _op("add_wire(pts=None, x1=None, y1=None, x2=None, y2=None, tag=None)", "Draw schematic wires. Where one meets the middle of another they get a junction. With a tag, a later call replaces these wires.", "schematic wire line junction"),
    _op("add_label(name, x, y, angle=0, shape='bidirectional', tag=None)", "Add a local net label.", "schematic label net"),
    _op("add_global_label(name, x, y, angle=0, shape='bidirectional', tag=None)", "Add a global net label.", "schematic label global net"),
    _op("add_hier_label(name, x, y, angle=0, shape='bidirectional', tag=None)", "Add a hierarchical label.", "schematic label sheet port"),
    _op("add_power(net, x, y, rot=0, lib_id=None, ref=None)", "Add a power symbol.", "schematic power gnd supply flag"),
    _op("add_no_connect(x, y)", "Add a no-connect mark.", "schematic no connect nc"),
    _op("add_block(x, y, width, height, title, tag=None)", "Draw a titled box round a group.", "schematic block box title group"),
    _op("add_sheet(name, file, x, y, w=25.4, h=20.32, pins=None, paper='A3', page='2', uuid=None)", "Add a sub-sheet, creating its file.", "schematic sheet hierarchy"),
    _op("add_netclass_directive(netclass, x, y)", "Attach a net class to a wire.", "schematic netclass directive"),
)

# What people and models write, and the name the engine knows.
KEY_ALIASES = {
    "reference": "ref", "designator": "ref", "angle": "rot", "rotation": "rot", "orientation": "rot",
    "points": "pts", "path": "pts", "waypoints": "pts", "polygon": "pts", "net_name": "net", "netname": "net",
    "track_width": "width", "w": "width", "h": "height", "footprint": "fp_id", "footprint_id": "fp_id", "symbol": "lib_id",
    "symbol_id": "lib_id", "layer_name": "layer", "via_size": "size", "via_drill": "drill", "diameter": "size",
    "direction": "dir", "distance": "dist", "gap_mm": "gap", "width_mm": "width", "pitch_mm": "pitch", "clearance_mm": "clearance",
    "clearance": "clearance_mm", "pad_num": "pad", "pin_num": "pin", "label": "name", "string": "text", "max_steps": "max_expansions", "color": "soldermask_color",
}
OP_ALIASES = {
    "place": "place_footprint", "move": "place_footprint", "move_footprint": "place_footprint", "add_footprint": "place_footprint",
    "track": "route_track", "add_track": "route_track", "trace": "route_track", "diffpair": "route_diffpair", "via": "add_via",
    "zone": "add_zone", "pour": "add_zone", "keepout": "add_keepout", "text": "add_text", "add_board_text": "add_text", "board_text": "add_text", "outline": "set_outline", "teardrops": "add_teardrops",
    "add_functional_block": "add_block", "add_component": "add_symbol", "no_connect": "add_no_connect", "wire": "add_wire", "label": "add_label",
}
