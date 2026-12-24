"""Neutron's own recipes, on the same contract as the ones a project or a script defines.

The subcircuits are starting points: parts, footprints, pad nets and a rough placement. Check every part against its
current datasheet before you order.
"""
from __future__ import annotations

import json
import math
from typing import TYPE_CHECKING, Any, NamedTuple

from . import board, kicli, libraries, sexpr
from .errors import NeutronError
from .recipes import builtin
from .sexpr import Sym

if TYPE_CHECKING:
    from .sdk import Neutron


class _p(NamedTuple):
    role: str
    value: str
    mpn: str
    lcsc: str
    fp: str
    x: float
    y: float
    rot: float
    pins: dict[str, str]
    datasheet: str = ""


def _turn(x: float, y: float, deg: float) -> tuple[float, float]:
    """KiCad's rotation: anticlockwise on the screen, with y pointing down."""
    a = math.radians(deg)
    return x * math.cos(a) + y * math.sin(a), -x * math.sin(a) + y * math.cos(a)


def _subcircuit(name: str, summary: str, tags: str, size: tuple[float, float], ports: tuple[str, ...], parts: tuple[_p, ...], keepouts: tuple[tuple[Any, ...], ...] = (), not_placed: str = "") -> None:
    """Register a recipe that places a group of parts with their nets."""
    info: dict[str, Any] = {"ports": list(ports), "size_mm": list(size), "parts": [f"{p.role} {p.value}" for p in parts]}
    if not_placed:
        info["not_placed"] = not_placed

    def run(nt: "Neutron", x: float, y: float, rot: float, prefix: str, net_map: dict[str, str] | None) -> dict[str, Any]:
        pre = prefix if not prefix or prefix.endswith("_") else f"{prefix}_"
        inner = {n for p in parts for n in p.pins.values()}
        given = dict(net_map or {})
        wrong = sorted(given.keys() - inner)
        if wrong:
            raise NeutronError(f"net_map has no net {wrong[0]!r}. The ports are {', '.join(ports)}.")
        project = nt._cache.project_dir()
        placed = []
        with nt.edit_board() as ast:
            names = board.all_names(ast)
            taken = {sexpr.get_property(f, "Reference") for f in sexpr.find(ast, "footprint")}

            def net(n: str) -> str:
                if n in given:
                    return board.resolve(names, given[n])
                return board.resolve(names, n) if n in ports else pre + n
            for p in parts:
                ref = pre + p.role
                if ref in taken:
                    raise NeutronError(f"{ref} is on the board already. Give this copy its own prefix.")
                dx, dy = _turn(p.x, p.y, rot)
                at = [round(x + dx, 4), round(y + dy, 4), round((p.rot + rot) % 360, 2)]
                ast.append(_footprint(libraries.load_footprint_ast(p.fp, project), p, ref, at, {k: net(v) for k, v in p.pins.items()}))
                placed.append(ref)
        areas = []
        for label, x0, y0, x1, y1 in keepouts:
            pts = [[round(x + a, 4), round(y + b, 4)] for a, b in (_turn(px, py, rot) for px, py in ((x0, y0), (x1, y0), (x1, y1), (x0, y1)))]
            nt.add_keepout(pts=pts, layers=board.copper_layers(nt._board()), name=pre + label)
            areas.append(pre + label)
        out: dict[str, Any] = {"placed": placed, "ports": {n: given.get(n, n) for n in ports}}
        if areas:
            out["keepouts"] = areas
        if not_placed:
            out["not_placed"] = not_placed
        return out

    builtin(summary + " Check the parts against their datasheets.", {
        "x": "number", "y": "number", "rot": 0.0,
        "prefix": {"type": "string", "default": "", "desc": "put before each reference and inner net, so a second copy does not collide"},
        "net_map": {"type": "object", "default": None, "desc": "port name to board net, {'+3V3': 'VDD_IO'}"},
    }, "subcircuit " + tags, name=name, **info)(run)


def _footprint(fp: list[Any], p: _p, ref: str, at: list[float], nets: dict[str, str]) -> list[Any]:
    """A library footprint as a board item. Pad angles are absolute on a board."""
    fp[:] = [fp[0], p.fp, *(c for c in fp[2:] if not (isinstance(c, list) and c and c[0] in ("version", "generator", "generator_version", "uuid", "at")))]
    sexpr.refresh_uuids(fp, force=True)
    fp[2:2] = [[Sym("uuid"), sexpr.new_uuid()], [Sym("at"), *at]]
    sexpr.set_property(fp, "Reference", ref, hide=False)
    sexpr.set_property(fp, "Value", p.value, hide=False)
    for key, value in (("Datasheet", p.datasheet), ("MPN", p.mpn), ("LCSC", "" if p.lcsc == "Consigned" else p.lcsc), ("Sourcing", "Consigned" if p.lcsc == "Consigned" else "JLC/LCSC")):
        if not value:
            continue
        if any(q[1] == key for q in sexpr.find(fp, "property")):
            sexpr.set_property(fp, key, value)
        else:
            fp.append(board.hidden_property(key, value, f"{ref}:{key}:{at}"))
    for item in fp[2:]:
        if isinstance(item, list) and item and item[0] in ("pad", "property"):
            pos = sexpr.first(item, "at")
            if pos is not None and at[2]:
                turned = round((float(pos[3] if len(pos) > 3 else 0) + at[2]) % 360, 2)
                pos[3:] = [turned]
        if isinstance(item, list) and item and item[0] == "pad" and nets.get(str(item[1])):
            item[:] = [c for c in item if not (isinstance(c, list) and c and c[0] == "net")]
            item.append([Sym("net"), nets[str(item[1])]])
    return fp


_subcircuit(
    "usbc_ft231xq_debug",
    "USB-C debug port: 16-pin socket, ESD array, FT231XQ USB-UART at 3.3 V, auto reset and boot-select circuit.",
    "usb serial uart ftdi debug esd interface", (13.5, 25.0), ("UART_TX", "UART_RX", "MCU_NRST", "BOOT0_SWCLK", "+3V3", "GND"), (
        _p("J_USB", "TYPE-C-31-M-12", "TYPE-C-31-M-12", "C165948", "Connector_USB:USB_C_Receptacle_HRO_TYPE-C-31-M-12", 0.0, 0.0, 0, {"A1": "GND", "B12": "GND", "B1": "GND", "A12": "GND", "SH": "GND", "A4": "USB_VBUS", "B9": "USB_VBUS", "B4": "USB_VBUS", "A9": "USB_VBUS", "A5": "USB_CC1", "B5": "USB_CC2", "A6": "USB_DP", "B6": "USB_DP", "A7": "USB_DN", "B7": "USB_DN"}),
        _p("D_ESD", "USBLC6-2SC6", "USBLC6-2SC6", "C7519", "Package_TO_SOT_SMD:SOT-23-6", -0.7, -8.4, 90, {"1": "USB_DP", "2": "GND", "3": "USB_DN", "4": "USB_DN", "5": "USB_VBUS", "6": "USB_DP"}),
        _p("U_FTDI", "FT231XQ-R", "FT231XQ-R", "C86958", "Package_DFN_QFN:QFN-20-1EP_4x4mm_P0.5mm_EP2.5x2.5mm_ThermalVias", -0.7, -15.4, 0, {"1": "UART_TX", "3": "GND", "8": "USB_DP", "9": "USB_DN", "10": "+3V3", "11": "+3V3", "12": "+3V3", "13": "GND", "17": "UART_RX", "18": "USB_DTR_N", "19": "USB_RTS_N", "20": "+3V3", "21": "GND", "": "GND"}, datasheet="https://ftdichip.com/wp-content/uploads/2020/08/DS_FT231X.pdf"),
        _p("D_RST", "BAT54", "BAT54", "C37704", "Package_TO_SOT_SMD:SOT-23", 0.8, -24.0, 0, {"1": "MCU_NRST", "3": "USB_RTS_N"}),
        _p("Q_BOOT", "MMBT3906", "MMBT3906", "C2146", "Package_TO_SOT_SMD:SOT-23", -6.2, -24.0, 0, {"1": "USB_BOOT_B", "2": "+3V3", "3": "USB_BOOT_C"}),
        _p("R_CC1", "5.1k", "RC0402FR-075K1L", "C25905", "Resistor_SMD:R_0402_1005Metric", -3.8, -7.7, 90, {"1": "USB_CC1", "2": "GND"}),
        _p("R_CC2", "5.1k", "RC0402FR-075K1L", "C25905", "Resistor_SMD:R_0402_1005Metric", 3.0, -6.2, 0, {"1": "USB_CC2", "2": "GND"}),
        _p("R_DTR", "10k", "RC0402FR-0710KL", "C25744", "Resistor_SMD:R_0402_1005Metric", -2.7, -24.0, 0, {"1": "USB_DTR_N", "2": "USB_BOOT_B"}),
        _p("R_BOOT", "4.7k", "RC0402FR-074K7L", "C25900", "Resistor_SMD:R_0402_1005Metric", -7.8, -20.4, 90, {"1": "USB_BOOT_C", "2": "BOOT0_SWCLK"}),
        _p("C_V3", "100n", "CL05B104KO5NNNC", "C1525", "Capacitor_SMD:C_0402_1005Metric", 3.2, -21.0, 90, {"1": "+3V3", "2": "GND"}),
        _p("C_VCC", "100n", "CL05B104KO5NNNC", "C1525", "Capacitor_SMD:C_0402_1005Metric", -4.6, -15.4, 90, {"1": "+3V3", "2": "GND"}),
    ),
)

_subcircuit(
    "can_fd_isolated",
    "Isolated CAN-FD channel: ISO1042 transceiver, ESD diode, split 120 ohm termination and an isolation keepout on every copper layer.",
    "can canfd automotive isolated transceiver termination interface", (30.0, 14.0), ("CAN_TXD", "CAN_RXD", "+3V3", "GND", "ISO_5V", "ISO_GND", "CANH", "CANL"), (
        _p("U_CAN", "ISO1042DWVR", "ISO1042DWVR", "C2655144", "Package_SO:SOIC-8_7.5x5.85mm_P1.27mm", 0.0, 0.0, 0, {"1": "+3V3", "2": "CAN_TXD", "3": "CAN_RXD", "4": "GND", "5": "ISO_GND", "6": "CANL", "7": "CANH", "8": "ISO_5V"}),
        _p("C_PRI", "100n", "CL05B104KO5NNNC", "C1525", "Capacitor_SMD:C_0402_1005Metric", -7.6, -1.5, 90, {"1": "+3V3", "2": "GND"}),
        _p("C_ISO", "100n", "CL05B104KO5NNNC", "C1525", "Capacitor_SMD:C_0402_1005Metric", 7.6, -1.5, 90, {"1": "ISO_5V", "2": "ISO_GND"}),
        _p("R_T1", "60.4", "RC0603FR-0760R4L", "C25885", "Resistor_SMD:R_0603_1608Metric", 8.2, 1.5, 0, {"1": "CANH", "2": "CAN_SPLIT"}),
        _p("R_T2", "60.4", "RC0603FR-0760R4L", "C25885", "Resistor_SMD:R_0603_1608Metric", 8.2, 3.5, 0, {"1": "CANL", "2": "CAN_SPLIT"}),
        _p("C_SPLIT", "4.7n/100V", "CL10B472KC8NNNC", "C1618", "Capacitor_SMD:C_0603_1608Metric", 8.2, 5.5, 0, {"1": "CAN_SPLIT", "2": "ISO_GND"}),
        _p("D_ESD", "PESD2CAN", "PESD2CAN,215", "C110474", "Package_TO_SOT_SMD:SOT-23", 12.5, 3.0, 0, {"1": "CANH", "2": "CANL", "3": "ISO_GND"}),
    ),
    keepouts=(("ISO_MOAT", -4.0, -5.0, 4.0, 5.0),),
)

_subcircuit(
    "t1_1000baset1_frontend",
    "1000BASE-T1 front end: line ESD diode, DC-blocking capacitors, common-mode termination and the plane cutout for the choke.",
    "ethernet automotive single pair mdi phy magnetics interface", (18.0, 26.0), ("T1_MDI_P", "T1_MDI_N", "GND"), (
        _p("D_ESD", "ESD2CANXL24-Q1", "ESD2CANXL24DBZRQ1", "Consigned", "Package_TO_SOT_SMD:SOT-23", 0.0, 0.0, 0, {"1": "T1_LINE_P", "2": "T1_LINE_N", "3": "GND"}),
        _p("C_AC_P", "100n", "CL05B104KO5NNNC", "C1525", "Capacitor_SMD:C_0402_1005Metric", -0.8, 8.0, 90, {"1": "T1_CMC_P", "2": "T1_MDI_P"}),
        _p("C_AC_N", "100n", "CL05B104KO5NNNC", "C1525", "Capacitor_SMD:C_0402_1005Metric", 0.8, 8.0, 90, {"1": "T1_CMC_N", "2": "T1_MDI_N"}),
        _p("R_CM_P", "1k", "RC0603FR-071KL", "C21190", "Resistor_SMD:R_0603_1608Metric", -4.1, 2.0, 0, {"1": "T1_LINE_P", "2": "T1_CM_MID"}),
        _p("R_CM_N", "1k", "RC0603FR-071KL", "C21190", "Resistor_SMD:R_0603_1608Metric", 4.1, 2.0, 0, {"1": "T1_LINE_N", "2": "T1_CM_MID"}),
        _p("C_CM", "4.7n/100V", "CL10B472KC8NNNC", "C1618", "Capacitor_SMD:C_0603_1608Metric", 4.1, 4.0, 0, {"1": "T1_CM_MID", "2": "GND"}),
    ),
    keepouts=(("CMC_CUTOUT", -2.2, 2.2, 2.2, 6.2),),
    not_placed="the connector (net T1_LINE_P/N) and the common-mode choke (T1_LINE_P/N to T1_CMC_P/N)",
)

_subcircuit(
    "stm32g0_core",
    "STM32G0B1 in LQFP-32 with supply decoupling, reset filter and a status LED.",
    "mcu microcontroller stm32 decoupling reset led swd", (18.0, 16.0), ("+3V3", "GND", "MCU_NRST", "SWCLK", "SWDIO", "STAT_LED"), (
        _p("U_MCU", "STM32G0B1KBT6", "STM32G0B1KBT6", "C2985525", "Package_QFP:LQFP-32_7x7mm_P0.8mm", 0.0, 0.0, 0, {"4": "+3V3", "5": "GND", "6": "MCU_NRST", "24": "SWDIO", "25": "SWCLK"}),
        _p("C_VDD1", "100n", "CL05B104KO5NNNC", "C1525", "Capacitor_SMD:C_0402_1005Metric", -6.5, -2.5, 0, {"1": "+3V3", "2": "GND"}),
        _p("C_VDD2", "4.7u", "CL10A475KP8NNNC", "C19666", "Capacitor_SMD:C_0603_1608Metric", -7.1, 0.0, 0, {"1": "+3V3", "2": "GND"}),
        _p("C_NRST", "100n", "CL05B104KO5NNNC", "C1525", "Capacitor_SMD:C_0402_1005Metric", -6.5, 2.5, 0, {"1": "MCU_NRST", "2": "GND"}),
        _p("R_LED", "1k", "RC0402FR-071KL", "C11702", "Resistor_SMD:R_0402_1005Metric", 6.5, 2.0, 0, {"1": "STAT_LED", "2": "LED_A"}),
        _p("D_STAT", "GREEN", "19-217/GHC-YR1S2/3T", "C72043", "LED_SMD:LED_0603_1608Metric", 7.1, 4.0, 0, {"1": "GND", "2": "LED_A"}),
    ),
    not_placed="the SWD header, and the GPIO that drives STAT_LED",
)

_subcircuit(
    "buck_wide_3v3_hotrod",
    "Input protection and capacitors for a 9 to 36 V buck to 3.3 V: reverse-polarity diode, 36 V TVS, input and output capacitors.",
    "buck dcdc power supply regulator protection tvs reverse polarity automotive 12v 24v", (22.0, 14.0), ("VIN_RAW", "VIN_PROT", "+3V3", "GND"), (
        _p("D_REV", "SS54", "SS54", "C22452", "Diode_SMD:D_SMC", 0.0, 0.0, 0, {"1": "VIN_PROT", "2": "VIN_RAW"}),
        _p("D_TVS", "SMBJ36A", "SMBJ36A", "C85478", "Diode_SMD:D_SMB", 0.0, -6.5, 0, {"1": "VIN_PROT", "2": "GND"}),
        _p("C_IN1", "10u/50V", "CL31B106KBHNNNE", "C13585", "Capacitor_SMD:C_1206_3216Metric", 6.5, -2.5, 90, {"1": "VIN_PROT", "2": "GND"}),
        _p("C_OUT1", "22u/10V", "CL21A226MPQNNNE", "C45783", "Capacitor_SMD:C_0805_2012Metric", 11.0, -2.5, 90, {"1": "+3V3", "2": "GND"}),
    ),
    not_placed="the converter itself, for example an LMR33630 or TPSM63603, between VIN_PROT and +3V3",
)

_subcircuit(
    "kelvin_shunt_sense",
    "2512 current shunt with Kelvin pickup resistors and a differential filter capacitor.",
    "current sense shunt kelvin amplifier measurement power", (10.0, 8.0), ("SHUNT_IN", "SHUNT_OUT", "SENSE_P", "SENSE_N"), (
        _p("R_SHUNT", "2m/3W", "WSL25122L000FEA", "Consigned", "Resistor_SMD:R_2512_6332Metric", 0.0, 0.0, 0, {"1": "SHUNT_IN", "2": "SHUNT_OUT"}),
        _p("R_KP", "10", "RC0402FR-0710RL", "C25077", "Resistor_SMD:R_0402_1005Metric", -1.2, 3.8, 90, {"1": "SHUNT_IN", "2": "SENSE_P"}),
        _p("R_KN", "10", "RC0402FR-0710RL", "C25077", "Resistor_SMD:R_0402_1005Metric", 1.2, 3.8, 90, {"1": "SHUNT_OUT", "2": "SENSE_N"}),
        _p("C_KELV", "33n", "CL05B333KO5NNNC", "C1535", "Capacitor_SMD:C_0402_1005Metric", 0.0, 5.4, 0, {"1": "SENSE_P", "2": "SENSE_N"}),
    ),
)


# ------------------------------------------------------------------ Workflows

@builtin("Bring the board in line with the schematic (parts, values, part numbers, nets) and compare the two afterwards.",
         {"add_missing": {"default": True, "desc": "add footprints the board lacks, in a row to place later"}, "remove_extra": {"default": False, "desc": "delete footprints the schematic does not have"}},
         "sync schematic pcb netlist parity update import")
def sync_sch_to_pcb(nt: "Neutron", add_missing: bool, remove_extra: bool) -> dict[str, Any]:
    out = nt.sync_to_pcb(add_missing=add_missing, remove_extra=remove_extra)
    par = nt.parity()
    out["parity"] = "matches" if par.pop("ok") else par
    return out


@builtin("Resistance, voltage drop and copper loss of a routed net, with a verdict against a limit.",
         {"net": "net", "current_a": {"type": "number", "min": 0}, "copper_oz": {"type": "number", "default": 1.0, "min": 0.1}, "temp_c": 75.0, "max_drop_mv": {"type": "number", "default": None}},
         "voltage drop ir resistance power loss current copper dc")
def pcb_dc_drop(nt: "Neutron", net: str, current_a: float, copper_oz: float, temp_c: float, max_drop_mv: float | None) -> dict[str, Any]:
    out = nt.dc_drop(net, current_a, copper_oz=copper_oz, temp_c=temp_c)
    if max_drop_mv is not None:
        out["within_limit"] = out["drop_mv"] <= max_drop_mv
    return out


@builtin("Release package: ERC, DRC with schematic parity, Gerbers and drill zip, JLCPCB BOM and placement files, schematic PDF and 3D views. Says whether the board is clean.",
         {"out_dir": {"type": "path", "default": "fab"}, "renders": True, "require_clean": {"default": False, "desc": "stop with an error instead of exporting a board with findings"}},
         "fab manufacture gerber bom cpl jlcpcb order production release package")
def fab_release(nt: "Neutron", out_dir: str, renders: bool, require_clean: bool) -> dict[str, Any]:
    erc = nt.erc()
    drc = nt.drc(save_board=True, parity=True)
    counts = {
        "erc_errors": erc["errors"], "erc_warnings": erc["warnings"], "drc_errors": drc["errors"], "drc_warnings": drc["warnings"],
        "unconnected": drc["unconnected_count"], "parity": drc["schematic_parity_count"],
    }
    clean = not any(counts.values())
    if require_clean and not clean:
        raise NeutronError("Not clean: " + ", ".join(f"{k} {v}" for k, v in counts.items() if v) + ". See nt.erc() and nt.drc(parity=True).")
    files = nt.fab(out_dir)
    cache = nt._cache
    sch = cache.resolve_file(".kicad_sch")
    pdf = cache.out_path(f"{out_dir}/{sch.stem}-schematic.pdf", sch.parent)
    done = kicli.run_cli(["sch", "export", "pdf", "-o", str(pdf), str(sch)])
    if done.returncode or not pdf.is_file():
        raise NeutronError(f"Schematic PDF failed: {(done.stderr or done.stdout).strip()[:300]}")
    out: dict[str, Any] = {"clean": clean, "checks": counts, "zones_refilled": drc.get("zones_refilled", False), **files, "schematic_pdf": cache.show(pdf)}
    if renders:
        out["renders"] = [nt.render(f"{out_dir}/{side}.png", target="3d", side=side, show=False)["path"] for side in ("top", "bottom")]
    out["report"] = cache.show(_report(nt, out_dir, out))
    return out


def _report(nt: "Neutron", out_dir: str, data: dict[str, Any]) -> Any:
    path = nt._cache.out_path(f"{out_dir}/release.json", nt._cache.project_dir())
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return path
