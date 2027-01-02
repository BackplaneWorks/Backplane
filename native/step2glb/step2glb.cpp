// backplane-step2glb: a STEP file to a GLB with OpenCascade, natively (no FreeCAD, no Bun, no Python).
//
//   backplane-step2glb IN.step OUT.glb [--linear MM] [--relative] [--angular RAD] [--parts DIR]
//   (--relative: --linear is a share of each edge's size, not millimetres)
//   [--fine x0,y0,z0,x1,y1,z1 --fine-linear L --fine-angular A [--fine-min MM]]: the edges and faces that meet that box (millimetres) are meshed at L
//   and A instead, no segment under MM if given (careful: that also makes a small part coarser than L and A alone)
//
// Reads IN through XCAF (STEPCAFControl_Reader, colours on), meshes every distinct solid once with BRepMesh (several solids at a time on
// the machine's cores, each solid's faces in parallel when there are few), and writes OUT: millimetres, Z up, one mesh whose primitives
// are one colour each (a STEP's colour is linear light already in OCCT; glTF's baseColorFactor is linear light), as the FreeCAD scripts
// (native/host/src/files/scripts/freecad_gui.py) write it, so the hub reads both the same. Colours: a face's own, else its solid's, else a
// palette tint (opaque FreeCAD default grey-blue counts as no colour). Material extras mark those tints for KiCad.
// Surface opacity goes in baseColorFactor[3], with BLEND for translucent materials.
//
// --parts DIR: the model streams. Each batch of solids, the moment its meshes are done, is written as DIR/NNNN.glb (the same format) and
// said on stdout as `PART <triangles> <leaves> <file>` (the file last: its path may hold spaces); OUT is written after them all. Before the first: `OF <solids> <faces>`.
// Always on stdout: `TIME <stage> <ms>` per stage (read, transfer, mesh, write) and, last, `TRIS <triangles>`. Exit 0 only when OUT was
// written with at least one triangle; else a line saying why and exit 1 (2: bad arguments, 3: unreadable STEP).
#include <BRepAdaptor_Curve.hxx>
#include <BRepBuilderAPI_Copy.hxx>
#include <BRepMeshData_Model.hxx>
#include <BRepMesh_Context.hxx>
#include <BRepMesh_Deflection.hxx>
#include <BRepMesh_EdgeDiscret.hxx>
#include <BRepMesh_FaceDiscret.hxx>
#include <BRepMesh_MeshAlgoFactory.hxx>
#include <BRepMesh_ModelBuilder.hxx>
#include <BRepMesh_ShapeTool.hxx>
#include <BRep_Builder.hxx>
#include <GeomAdaptor_Curve.hxx>
#include <IMeshData_Edge.hxx>
#include <IMeshData_Face.hxx>
#include <IMeshData_PCurve.hxx>
#include <IMeshTools_MeshAlgo.hxx>
#include <OSD_Parallel.hxx>
#include <BRepBndLib.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <Bnd_Box.hxx>
#include <GCPnts_TangentialDeflection.hxx>
#include <IMeshTools_Parameters.hxx>
#include <Interface_Static.hxx>
#include <Message.hxx>
#include <Message_Messenger.hxx>
#include <Poly_Polygon3D.hxx>
#include <Poly_Triangle.hxx>
#include <Quantity_Color.hxx>
#include <BRep_Tool.hxx>
#include <Poly_Triangulation.hxx>
#include <ShapeProcess_OperLibrary.hxx>
#include <ShapeProcess_ShapeContext.hxx>
#include <XCAFPrs.hxx>
#include <XCAFPrs_IndexedDataMapOfShapeStyle.hxx>
#include <XCAFPrs_Style.hxx>
#include <XSAlgo_ShapeProcessor.hxx>
#include <STEPCAFControl_Reader.hxx>
#include <ShapeProcess.hxx>
#include <TDocStd_Document.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <XCAFApp_Application.hxx>
#include <XCAFDoc_ShapeTool.hxx>
#include <XCAFPrs_DocumentExplorer.hxx>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <deque>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <cstring>
#include <cstdarg>
#include <mutex>
#include <string>
#include <map>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

using Clock = std::chrono::steady_clock;
static double since(Clock::time_point t) { return std::chrono::duration<double, std::milli>(Clock::now() - t).count(); }
#if defined(__GNUC__) || defined(__clang__)
static void say(const char* fmt, ...) __attribute__((format(printf, 1, 2)));
#endif
static void say(const char* fmt, ...) { va_list a; va_start(a, fmt); vprintf(fmt, a); va_end(a); fputc('\n', stdout); fflush(stdout); }

// sRGB display value <-> linear light, per channel (glTF's rule; FreeCAD's script uses the same `lin`)
static double lin(double x) { return x <= 0.04045 ? x / 12.92 : std::pow((x + 0.055) / 1.055, 2.4); }
static double srgb(double x) { return x <= 0.0031308 ? x * 12.92 : 1.055 * std::pow(x, 1.0 / 2.4) - 0.055; }

// The palette the FreeCAD script tints an uncoloured solid from (display sRGB), and FreeCAD's default colour.
static const double PAL[6][3] = {{0.62, 0.66, 0.72}, {0.74, 0.68, 0.58}, {0.52, 0.62, 0.52}, {0.7, 0.58, 0.64}, {0.58, 0.7, 0.72}, {0.8, 0.8, 0.8}};
static const double FC_DEFAULT[3] = {0.8, 0.8, 0.901961};

// Keep the existing 10-bit RGB grouping. Opacity and the origin of the tint must
// match exactly: a real STEP colour can coincide with one of the viewer tints.
struct Colour { float r, g, b, alpha; bool uncolored; };
static uint64_t key_of(Colour c) {
  auto q = [](float v) { return (uint32_t)std::lround(std::clamp(v, 0.f, 1.f) * 1023.f); };
  uint32_t alpha;
  static_assert(sizeof alpha == sizeof c.alpha);
  std::memcpy(&alpha, &c.alpha, sizeof alpha);
  return uint64_t(alpha) << 32 | uint64_t(c.uncolored) << 30 | q(c.r) << 20 | q(c.g) << 10 | q(c.b);
}
static Colour palette(const double* s) {
  return {(float)lin(s[0]), (float)lin(s[1]), (float)lin(s[2]), 1.f, true};
}
// Whether a linear-light colour shows as FreeCAD's default (it means: nobody chose a colour)
static bool is_default(const Quantity_Color& c) {
  double v[3] = {c.Red(), c.Green(), c.Blue()};
  for (int k = 0; k < 3; k++) if (std::fabs(srgb(v[k]) - FC_DEFAULT[k]) >= 0.01) return false;
  return true;
}

// One colour's triangles: positions (mm, xyz) and indices, and the first vertex of each B-rep face in it (`extras.faces`: a face's
// triangles use only its own vertices, so a reader knows each triangle's face, and smooths normals within a face, crisp across faces)
struct Group { Colour c; std::vector<float> p; std::vector<uint32_t> i; std::vector<uint32_t> faces; };
struct LineGroup { Colour c; std::vector<float> p; std::vector<uint32_t> i; };
struct Model {
  std::vector<Group> groups; std::unordered_map<uint64_t, size_t> at;
  std::vector<LineGroup> line_groups; std::unordered_map<uint64_t, size_t> line_at;
  Group& of(Colour c) { auto k = key_of(c); auto f = at.find(k); if (f != at.end()) return groups[f->second]; at[k] = groups.size(); groups.push_back(Group{c, {}, {}, {}}); return groups.back(); }
  LineGroup& lines_of(Colour c) { auto k = key_of(c); auto f = line_at.find(k); if (f != line_at.end()) return line_groups[f->second]; line_at[k] = line_groups.size(); line_groups.push_back(LineGroup{c, {}, {}}); return line_groups.back(); }
  size_t tris() const { size_t n = 0; for (auto& g : groups) n += g.i.size() / 3; return n; }
  size_t lines() const { size_t n = 0; for (auto& g : line_groups) n += g.i.size() / 2; return n; }
};
// A solid that stands in several places with one colour: its triangles once, about its own origin, and the places.
struct Placed { Model m; std::vector<gp_Trsf> at; size_t tris() const { return m.tris() * at.size(); } };
// The most triangles the hub sends as meshed (STEP_TRIS, native/host/src/kicad/solid.rs): it thins more, for which it needs them flat.
static const size_t MOST_PLACED = 600000;

// The GLB the hub reads (kicad/glb.rs): one buffer, POSITION (float) and indices (uint32) a primitive, one material a colour.
// A placed solid is a mesh of its own, and a node a place.
static bool write_glb(const Model& all, const std::vector<Placed>& placed, const std::string& path, const std::string& name) {
  std::string bin, js; char tmp[512];
  std::string views, accs, mats, prims; int nv = 0, na = 0, nm = 0;
  auto num = [&](double v) { snprintf(tmp, sizeof tmp, "%.9g", std::isfinite(v) ? v : 0.0); return std::string(tmp); };
  auto material = [&](Colour c) {
    std::string json = "{\"pbrMetallicRoughness\":{\"baseColorFactor\":[" + num(c.r) + "," + num(c.g) + "," + num(c.b)
                     + "," + num(c.alpha) + "],\"metallicFactor\":0,\"roughnessFactor\":0.8}";
    if (c.alpha < 1.f) json += ",\"alphaMode\":\"BLEND\"";
    if (c.uncolored) json += ",\"extras\":{\"backplaneUncolored\":true}";
    return json + "}";
  };
  auto mesh = [&](const Model& m) {
  prims.clear();
  for (auto& g : m.groups) {
    if (g.i.empty()) continue;
    float lo[3] = {INFINITY, INFINITY, INFINITY}, hi[3] = {-INFINITY, -INFINITY, -INFINITY};
    for (size_t k = 0; k < g.p.size(); k++) { lo[k % 3] = std::min(lo[k % 3], g.p[k]); hi[k % 3] = std::max(hi[k % 3], g.p[k]); }
    size_t off = bin.size(); bin.append((const char*)g.p.data(), g.p.size() * 4);
    if (nv) { views += ","; }
    views += "{\"buffer\":0,\"byteOffset\":" + std::to_string(off) + ",\"byteLength\":" + std::to_string(g.p.size() * 4) + ",\"target\":34962}"; nv++;
    if (na) { accs += ","; }
    accs += "{\"bufferView\":" + std::to_string(nv - 1) + ",\"componentType\":5126,\"count\":" + std::to_string(g.p.size() / 3) + ",\"type\":\"VEC3\",\"min\":[" + num(lo[0]) + "," + num(lo[1]) + "," + num(lo[2]) + "],\"max\":[" + num(hi[0]) + "," + num(hi[1]) + "," + num(hi[2]) + "]}"; na++;
    off = bin.size(); bin.append((const char*)g.i.data(), g.i.size() * 4);
    views += ",{\"buffer\":0,\"byteOffset\":" + std::to_string(off) + ",\"byteLength\":" + std::to_string(g.i.size() * 4) + ",\"target\":34963}"; nv++;
    accs += ",{\"bufferView\":" + std::to_string(nv - 1) + ",\"componentType\":5125,\"count\":" + std::to_string(g.i.size()) + ",\"type\":\"SCALAR\"}"; na++;
    if (nm) { mats += ","; }
    mats += material(g.c); nm++;
    std::string fs; for (size_t k = 0; k < g.faces.size(); k++) { if (k) fs += ","; fs += std::to_string(g.faces[k]); }
    if (!prims.empty()) { prims += ","; }
    prims += "{\"attributes\":{\"POSITION\":" + std::to_string(na - 2) + "},\"indices\":" + std::to_string(na - 1) + ",\"material\":" + std::to_string(nm - 1) + ",\"extras\":{\"faces\":[" + fs + "]}}";
  }
  for (auto& g : m.line_groups) {
    if (g.i.empty()) continue;
    float lo[3] = {INFINITY, INFINITY, INFINITY}, hi[3] = {-INFINITY, -INFINITY, -INFINITY};
    for (size_t k = 0; k < g.p.size(); k++) { lo[k % 3] = std::min(lo[k % 3], g.p[k]); hi[k % 3] = std::max(hi[k % 3], g.p[k]); }
    size_t off = bin.size(); bin.append((const char*)g.p.data(), g.p.size() * 4);
    if (nv) { views += ","; }
    views += "{\"buffer\":0,\"byteOffset\":" + std::to_string(off) + ",\"byteLength\":" + std::to_string(g.p.size() * 4) + ",\"target\":34962}"; nv++;
    if (na) { accs += ","; }
    accs += "{\"bufferView\":" + std::to_string(nv - 1) + ",\"componentType\":5126,\"count\":" + std::to_string(g.p.size() / 3) + ",\"type\":\"VEC3\",\"min\":[" + num(lo[0]) + "," + num(lo[1]) + "," + num(lo[2]) + "],\"max\":[" + num(hi[0]) + "," + num(hi[1]) + "," + num(hi[2]) + "]}"; na++;
    off = bin.size(); bin.append((const char*)g.i.data(), g.i.size() * 4);
    views += ",{\"buffer\":0,\"byteOffset\":" + std::to_string(off) + ",\"byteLength\":" + std::to_string(g.i.size() * 4) + ",\"target\":34963}"; nv++;
    accs += ",{\"bufferView\":" + std::to_string(nv - 1) + ",\"componentType\":5125,\"count\":" + std::to_string(g.i.size()) + ",\"type\":\"SCALAR\"}"; na++;
    if (nm) { mats += ","; }
    mats += material(g.c); nm++;
    if (!prims.empty()) { prims += ","; }
    prims += "{\"mode\":1,\"attributes\":{\"POSITION\":" + std::to_string(na - 2) + "},\"indices\":" + std::to_string(na - 1) + ",\"material\":" + std::to_string(nm - 1) + "}";
  }
  };
  std::string meshes, nodes, roots; int nmesh = 0, nnode = 0;
  std::string nm_esc; for (char c : name) { if (c == '"' || c == '\\') nm_esc += '\\'; if ((unsigned char)c >= 0x20) nm_esc += c; }
  auto shown = [&](const Model& m, const std::vector<gp_Trsf>* at) {
    mesh(m); if (prims.empty()) return;
    meshes += std::string(nmesh ? "," : "") + "{\"primitives\":[" + prims + "]}";
    for (size_t k = 0; k < (at ? at->size() : 1); k++) {
      nodes += std::string(nnode ? "," : "") + "{" + (at ? "" : "\"name\":\"" + nm_esc + "\",") + "\"mesh\":" + std::to_string(nmesh);
      if (at) { nodes += ",\"matrix\":["; for (int c = 1; c <= 4; c++) for (int r = 1; r <= 4; r++) { if (c + r > 2) nodes += ","; nodes += num(r == 4 ? (c == 4) : (*at)[k].Value(r, c)); } nodes += "]"; }
      nodes += "}"; roots += (nnode ? "," : "") + std::to_string(nnode); nnode++;
    }
    nmesh++;
  };
  shown(all, nullptr);
  for (auto& p : placed) shown(p.m, &p.at);
  if (!nmesh) return false;
  js = "{\"asset\":{\"version\":\"2.0\",\"generator\":\"backplane-step2glb (OpenCascade)\",\"extras\":{\"unit\":\"mm\",\"up\":\"Z\"}},\"buffers\":[{\"byteLength\":" + std::to_string(bin.size()) + "}],\"bufferViews\":[" + views + "],\"accessors\":[" + accs + "],\"materials\":[" + mats + "],\"meshes\":[" + meshes + "],\"nodes\":[" + nodes + "],\"scenes\":[{\"nodes\":[" + roots + "]}],\"scene\":0}";
  while (js.size() % 4) js += ' ';
  while (bin.size() % 4) bin += '\0';
  std::string part = path + ".part";
  FILE* f = fopen(part.c_str(), "wb"); if (!f) return false;
  auto u32 = [&](uint32_t v) { fwrite(&v, 4, 1, f); };
  u32(0x46546C67); u32(2); u32((uint32_t)(12 + 8 + js.size() + 8 + bin.size()));
  u32((uint32_t)js.size()); u32(0x4E4F534A); fwrite(js.data(), 1, js.size(), f);
  u32((uint32_t)bin.size()); u32(0x004E4942); fwrite(bin.data(), 1, bin.size(), f);
  bool ok = fflush(f) == 0 && !ferror(f); ok = fclose(f) == 0 && ok;
  // std::filesystem::rename replaces an existing file on every system (C's rename does not on Windows)
  std::error_code ec;
  if (ok) std::filesystem::rename(part, path, ec);
  if (!ok || ec) { std::remove(part.c_str()); return false; }
  return true;
}

// A distinct solid: as read (no healing yet), the colours its faces carry in the STEP (by face), then healed, with those colours moved
// onto the healed faces, then meshed.
struct Solid {
  TopoDS_Shape raw; std::vector<TopoDS_Shape> healed; TDF_Label label; size_t faces = 0; bool fine = false, inside_out = false; std::vector<Bnd_Box> nearby;
  std::vector<TopoDS_Shape> chunks; double size = 0; std::atomic<size_t> left{0};  // a big solid's faces in runs (split), its size
  std::unordered_map<const void*, Colour> raw_colour, colour;  // by face TShape
};
// A leaf of the assembly: where it is, which solid it shows, and its colour where its faces have none (its own, else a tint).
struct Leaf { TopLoc_Location at; size_t solid; Colour tint; };

static bool has_colour(const XCAFPrs_Style& style) {
  return style.IsSetColorSurf() && (style.GetColorSurfRGBA().Alpha() < 1.f || !is_default(style.GetColorSurf()));
}
static Colour surface(const XCAFPrs_Style& style) {
  const auto& q = style.GetColorSurf();
  // XCAF has already converted STEP transparency to opacity.
  return {(float)q.Red(), (float)q.Green(), (float)q.Blue(), style.GetColorSurfRGBA().Alpha(), false};
}
// The colours a solid's faces carry (XCAF's sub-shape styles), by the face; a style on the whole solid is the leaf's, not a face's.
static void face_colours(Solid& s) {
  XCAFPrs_IndexedDataMapOfShapeStyle st; XCAFPrs::CollectStyleSettings(s.label, TopLoc_Location(), st);
  // bigger sub-shapes first, faces last: a face's own colour wins over its shell's
  for (int pass = 0; pass < 2; pass++)
    for (XCAFPrs_IndexedDataMapOfShapeStyle::Iterator it(st); it.More(); it.Next()) {
      const TopoDS_Shape& k = it.Key(); const XCAFPrs_Style& y = it.Value();
      if (k.TShape() == s.raw.TShape() || !has_colour(y)) continue;
      if ((k.ShapeType() == TopAbs_FACE) != (pass == 1)) continue;
      for (TopExp_Explorer f(k, TopAbs_FACE); f.More(); f.Next()) s.raw_colour[f.Current().TShape().get()] = surface(y);
    }
}
// Healing a shape as the STEP reader does (its parameters, FixShape), on any thread; the faces' colours follow them to what they became.
using FaceColours = std::unordered_map<const void*, Colour>;
static TopoDS_Shape heal(const TopoDS_Shape& raw, const FaceColours& raw_colour, FaceColours& colour, const XSAlgo_ShapeProcessor::ParameterMap& params, const ShapeProcess::OperationsFlags& ops) {
  XSAlgo_ShapeProcessor proc(params);
  TopoDS_Shape h = proc.ProcessShape(raw, ops, Message_ProgressRange());
  if (h.IsNull()) h = raw;
  if (raw_colour.empty()) return h;
  Handle(ShapeProcess_ShapeContext) ctx = proc.GetContext();
  for (TopExp_Explorer f(raw, TopAbs_FACE); f.More(); f.Next()) {
    auto c = raw_colour.find(f.Current().TShape().get()); if (c == raw_colour.end()) continue;
    const TopoDS_Shape* now = (!ctx.IsNull() && ctx->Map().IsBound(f.Current())) ? &ctx->Map().Find(f.Current()) : &f.Current();
    for (TopExp_Explorer g(*now, TopAbs_FACE); g.More(); g.Next()) colour[g.Current().TShape().get()] = c->second;
  }
  return h;
}

// --- One solid on several cores -----------------------------------------------------------------------------------------------------
// The healer walks a solid's faces one after another, and it is most of a big part's time (it computes the curves on each curved face
// that the file does not hold). So a big solid's faces go in runs of CHUNK, each a shell with topology of its own (the geometry is
// shared, and only read), healed and meshed on its own thread. An edge between two runs is meshed twice, from the same curve with the
// same limits (`Limits` and the whole solid's size), so to the same points.
static const size_t CHUNK = 48;
// A solid whose shells are not consistently oriented is left whole: only the healer, seeing all of it, can turn its faces.
static bool oriented(const TopoDS_Shape& s) {
  std::unordered_map<const void*, int> uses;  // by edge: +1 forward, -1 reversed; two faces that agree on a side cancel
  for (TopExp_Explorer f(s, TopAbs_FACE); f.More(); f.Next())
    for (TopExp_Explorer e(f.Current(), TopAbs_EDGE); e.More(); e.Next()) {
      int& u = uses[e.Current().TShape().get()]; u += e.Current().Orientation() == TopAbs_REVERSED ? -1 : 1;
      if (u > 1 || u < -1) return false;
    }
  return true;
}
static void split(Solid& s) {
  Bnd_Box b; for (TopExp_Explorer v(s.raw, TopAbs_VERTEX); v.More(); v.Next()) b.Add(BRep_Tool::Pnt(TopoDS::Vertex(v.Current())));
  if (b.IsVoid() || !oriented(s.raw)) return;
  BRepMesh_ShapeTool::BoxMaxDimension(b, s.size);
  const size_t n = (s.faces + CHUNK - 1) / CHUNK, each = (s.faces + n - 1) / n; size_t k = 0;
  BRep_Builder bb;
  for (TopExp_Explorer f(s.raw, TopAbs_FACE); f.More(); f.Next(), k++) {
    if (k % each == 0) { TopoDS_Shell sh; bb.MakeShell(sh); s.chunks.push_back(sh); }
    bb.Add(s.chunks.back(), f.Current());
  }
}
// The healer turns an inside-out solid by its whole; the runs of one cannot tell. Its volume, from the triangles, can.
static double volume(const std::vector<TopoDS_Shape>& in) {
  double v = 0;
  for (auto& s : in) for (TopExp_Explorer e(s, TopAbs_FACE); e.More(); e.Next()) {
    const TopoDS_Face& f = TopoDS::Face(e.Current()); TopLoc_Location l; Handle(Poly_Triangulation) t = BRep_Tool::Triangulation(f, l); if (t.IsNull()) continue;
    const gp_Trsf T = l.Transformation(); double w = 0;
    for (int i = 1; i <= t->NbTriangles(); i++) { int a, b, c; t->Triangle(i).Get(a, b, c);
      w += t->Node(a).Transformed(T).XYZ().Dot(t->Node(b).Transformed(T).XYZ().Crossed(t->Node(c).Transformed(T).XYZ())); }
    v += f.Orientation() == TopAbs_REVERSED ? -w : w;
  }
  return v / 6;
}

// --- Detail by what can be seen -----------------------------------------------------------------------------------------------------
// OpenCascade's limits know nothing of the model's size: at one angle, a 0.3 mm ball on a circuit board gets the segments of a bore as
// wide as the board, and thousands of such balls and fillets were most of a big model. `sag` is how far a chord may stand from its
// curve wherever the angle asks for less (a share of the whole model's diagonal, SAG: a tenth of a pixel with the model filling a window),
// `least` the shortest segment on a free-form curve or surface. What is zoomed in on (--fine) is meshed
// again by the size of its box, not the model's, and only its edges and faces that meet the box: a whole board can be one solid, and all
// of it that fine was millions of triangles.
struct Limits { double sag = 0, least = 0; };
struct Seen {
  Limits all, close; double linear = 0, angular = 0;  // what is not near is meshed as at rest
  std::vector<Bnd_Box> nearby;                        // the --fine box in the solid's own axes, once a place of it that is zoomed in on
  // By its geometry alone: an edge between two runs of a solid is asked about in each, and must get the same points.
  bool is_far(const TopoDS_Shape& s) const {
    if (nearby.empty()) return true;
    Bnd_Box b; try { BRepBndLib::Add(s, b, Standard_False); } catch (Standard_Failure const&) { return false; }
    if (b.IsVoid()) return false;
    for (auto& n : nearby) if (!n.IsOut(b)) return false;
    return true;
  }
  const Limits& at(const TopoDS_Shape& s, IMeshTools_Parameters& p) const { if (!is_far(s)) return close; p.Deflection = linear; p.Angle = angular; return all; }
};
static const double SAG = 1.0 / 10000, LEAST = 1.0 / 3000, WIDEST = 0.7;
static double angle_at(double radius, double angle, double sag) { return radius > 0 ? std::max(angle, std::min(WIDEST, std::sqrt(8 * sag / radius))) : angle; }

class SeenEdges : public BRepMesh_EdgeDiscret {
public:
  explicit SeenEdges(const Seen& l) : seen(l) {}
protected:
  Standard_Boolean performInternal(const Handle(IMeshData_Model)& m, const IMeshTools_Parameters& p, const Message_ProgressRange&) Standard_OVERRIDE {
    if (m.IsNull()) return Standard_False;
    OSD_Parallel::For(0, m->EdgesNb(), [&](int i) { one(m, m->GetEdge(i), p); }, !p.InParallel);
    return Standard_True;
  }
private:
  // BRepMesh_EdgeDiscret::process for an edge never meshed before, with this edge's own angle
  void one(const Handle(IMeshData_Model)& m, const IMeshData::IEdgeHandle& e, IMeshTools_Parameters p) const {
    try {
      const Limits& lim = seen.at(e->GetEdge(), p);
      BRepMesh_Deflection::ComputeDeflection(e, m->GetMaxSize(), p);
      e->SetDeflection(std::max(e->GetDeflection(), lim.sag));
      double a, b; Handle(Geom_Curve) c = BRep_Tool::Curve(e->GetEdge(), a, b);
      if (!c.IsNull()) {
        GeomAdaptor_Curve g(c);
        if (g.GetType() == GeomAbs_Circle) e->SetAngularDeflection(angle_at(g.Circle().Radius(), e->GetAngularDeflection(), lim.sag)); else p.MinSize = std::max(p.MinSize, lim.least);
      }
      Handle(IMeshTools_CurveTessellator) t;
      if (e->IsFree()) t = CreateEdgeTessellator(e, p);
      else {
        for (int k = 0; k < e->PCurvesNb(); k++) BRepMesh_ShapeTool::CheckAndUpdateFlags(e, e->GetPCurve(k));
        const IMeshData::IPCurveHandle& pc = e->GetPCurve(0);
        t = CreateEdgeTessellator(e, pc->GetOrientation(), pc->GetFace(), p);
      }
      Tessellate3d(e, t, Standard_True);
      if (!e->IsFree()) Tessellate2d(e, Standard_True);
    } catch (Standard_Failure const&) { e->SetStatus(IMeshData_Failure); }
  }
  Seen seen;
};
class SeenFace : public IMeshTools_MeshAlgo {
public:
  SeenFace(const Handle(IMeshTools_MeshAlgo)& a, const Seen& l) : algo(a), seen(l) {}
  void Perform(const IMeshData::IFaceHandle& f, const IMeshTools_Parameters& given, const Message_ProgressRange& r) Standard_OVERRIDE {
    IMeshTools_Parameters p = given; const Handle(BRepAdaptor_Surface)& s = f->GetSurface();
    const Limits& lim = seen.at(f->GetFace(), p);
    f->SetDeflection(std::max(f->GetDeflection(), lim.sag));
    switch (s->GetType()) {
      case GeomAbs_Plane: break;
      case GeomAbs_Sphere: p.Angle = angle_at(s->Sphere().Radius(), p.Angle, lim.sag); break;
      case GeomAbs_Cylinder: p.Angle = angle_at(s->Cylinder().Radius(), p.Angle, lim.sag); break;
      // both circles of a torus take one angle: the wide one's
      case GeomAbs_Torus: p.Angle = angle_at(s->Torus().MajorRadius() + s->Torus().MinorRadius(), p.Angle, lim.sag); p.MinSize = std::max(p.MinSize, lim.least); break;
      default: p.MinSize = std::max(p.MinSize, lim.least);
    }
    algo->Perform(f, p, r);
  }
private:
  Handle(IMeshTools_MeshAlgo) algo; const Seen& seen;
};
class SeenFaces : public BRepMesh_MeshAlgoFactory {
public:
  explicit SeenFaces(const Seen& l) : seen(l) {}
  Handle(IMeshTools_MeshAlgo) GetAlgo(const GeomAbs_SurfaceType t, const IMeshTools_Parameters& p) const Standard_OVERRIDE {
    Handle(IMeshTools_MeshAlgo) a = BRepMesh_MeshAlgoFactory::GetAlgo(t, p); if (a.IsNull()) return a; return new SeenFace(a, seen);
  }
private:
  Seen seen;
};
// A run of faces is meshed as a part of its solid: the relative deflection depends on the whole's size.
class SizedBuilder : public BRepMesh_ModelBuilder {
public:
  explicit SizedBuilder(double s) : size(s) {}
protected:
  Handle(IMeshData_Model) performInternal(const TopoDS_Shape& s, const IMeshTools_Parameters& p) Standard_OVERRIDE {
    Handle(IMeshData_Model) m = BRepMesh_ModelBuilder::performInternal(s, p);
    if (size > 0 && p.Relative) if (Handle(BRepMeshData_Model) d = Handle(BRepMeshData_Model)::DownCast(m); !d.IsNull()) d->SetMaxSize(size);
    return m;
  }
private:
  double size;
};
static void mesh(const TopoDS_Shape& s, const IMeshTools_Parameters& p, double size, const Seen& seen) {
  Handle(BRepMesh_Context) c = new BRepMesh_Context(p.MeshAlgo);
  if (size > 0) c->SetModelBuilder(new SizedBuilder(size));
  if (seen.all.sag > 0) { c->SetEdgeDiscret(new SeenEdges(seen)); c->SetFaceDiscret(new BRepMesh_FaceDiscret(new SeenFaces(seen))); }
  BRepMesh_IncrementalMesh m; m.SetShape(s); m.ChangeParameters() = p; m.Perform(c);
}
// A leaf's triangles (and optional loose free edges as LINES) into a model, at their place in the assembly, each face in its colour.
static void add_leaf(Model& m, const Leaf& l, const Solid& s, bool free_edges, double linear, double angular) {
  for (auto& piece : s.healed) {
  TopoDS_Shape at = piece.Located(l.at);
  for (TopExp_Explorer e(at, TopAbs_FACE); e.More(); e.Next()) {
    const TopoDS_Face& f = TopoDS::Face(e.Current());
    TopLoc_Location fl; Handle(Poly_Triangulation) tr = BRep_Tool::Triangulation(f, fl);
    if (tr.IsNull() || tr->NbTriangles() == 0) continue;
    auto c = s.colour.find(f.TShape().get());
    Group& g = m.of(c == s.colour.end() ? l.tint : c->second);
    const gp_Trsf T = fl.Transformation(); const bool flip = (f.Orientation() == TopAbs_REVERSED) != s.inside_out;
    const uint32_t base = (uint32_t)(g.p.size() / 3); const int n = tr->NbNodes();
    g.faces.push_back(base);
    for (int i = 1; i <= n; i++) { gp_Pnt p = tr->Node(i).Transformed(T); g.p.push_back((float)p.X()); g.p.push_back((float)p.Y()); g.p.push_back((float)p.Z()); }
    for (int t = 1; t <= tr->NbTriangles(); t++) {
      int a, b, c3; tr->Triangle(t).Get(a, b, c3); if (flip) std::swap(b, c3);
      if (a < 1 || b < 1 || c3 < 1 || a > n || b > n || c3 > n) continue;
      g.i.push_back(base + a - 1); g.i.push_back(base + b - 1); g.i.push_back(base + c3 - 1);
    }
  }
  if (!free_edges) continue;
  for (TopExp_Explorer e(at, TopAbs_EDGE, TopAbs_FACE); e.More(); e.Next()) {
    const TopoDS_Edge& edge = TopoDS::Edge(e.Current());
    if (BRep_Tool::Degenerated(edge)) continue;
    TopLoc_Location el;
    Handle(Poly_Polygon3D) poly = BRep_Tool::Polygon3D(edge, el);
    LineGroup& lg = m.lines_of(l.tint);
    const uint32_t base = (uint32_t)(lg.p.size() / 3);
    int n = 0;
    if (!poly.IsNull() && poly->NbNodes() >= 2) {
      const gp_Trsf T = el.Transformation();
      const TColgp_Array1OfPnt& nodes = poly->Nodes();
      n = nodes.Length();
      for (int i = nodes.Lower(); i <= nodes.Upper(); i++) {
        gp_Pnt p = nodes.Value(i).Transformed(T);
        lg.p.push_back((float)p.X()); lg.p.push_back((float)p.Y()); lg.p.push_back((float)p.Z());
      }
    } else {
      BRepAdaptor_Curve curve(edge);
      GCPnts_TangentialDeflection disc(curve, angular, linear);
      n = disc.NbPoints();
      if (n < 2) continue;
      for (int i = 1; i <= n; i++) {
        gp_Pnt p = disc.Value(i);
        lg.p.push_back((float)p.X()); lg.p.push_back((float)p.Y()); lg.p.push_back((float)p.Z());
      }
    }
    for (int i = 0; i + 1 < n; i++) {
      lg.i.push_back(base + i);
      lg.i.push_back(base + i + 1);
    }
  }
  }
}

int main(int argc, char** argv) {
  if (argc < 3) { say("usage: backplane-step2glb IN.step OUT.glb [--linear MM|SHARE] [--relative] [--angular RAD] [--parts DIR] [--flat] [--full] [--free-edges]"); return 2; }
  std::string in = argv[1], out = argv[2], parts; double linear = 0.03, angular = 0.2; bool relative = false, free_edges = false, flat = false, full = false;
  double fine_box[6] = {0, 0, 0, 0, 0, 0}, fine_linear = 0.001, fine_angular = 0.05, fine_min = 0; bool fine = false;
  for (int i = 3; i < argc; i++) {
    std::string a = argv[i];
    if (a == "--relative") { relative = true; continue; }
    if (a == "--free-edges") { free_edges = true; continue; }
    if (a == "--flat") { flat = true; continue; }  // with --parts: equal parts written out once a place (the hub's BACKPLANE_STEP_FLAT)
    if (a == "--full") { full = true; continue; }  // --relative without the limits of what can be seen (Limits)
    if (i + 1 >= argc) { say("%s needs a value", a.c_str()); return 2; }
    if (a == "--fine") { fine = sscanf(argv[++i], "%lf,%lf,%lf,%lf,%lf,%lf", &fine_box[0], &fine_box[1], &fine_box[2], &fine_box[3], &fine_box[4], &fine_box[5]) == 6; if (!fine) { say("--fine needs x0,y0,z0,x1,y1,z1"); return 2; } continue; }
    if (a == "--fine-linear") { fine_linear = atof(argv[++i]); continue; }
    if (a == "--fine-angular") { fine_angular = atof(argv[++i]); continue; }
    if (a == "--fine-min") { fine_min = atof(argv[++i]); continue; }
    if (a == "--linear") linear = atof(argv[++i]); else if (a == "--angular") angular = atof(argv[++i]); else if (a == "--parts") parts = argv[++i];
    else { say("unknown argument %s", a.c_str()); return 2; }
  }
  if (!(linear > 0) || !(angular > 0)) { say("--linear and --angular must be positive"); return 2; }
  // OpenCascade's own messages (its reader's warnings) stay off stdout, which is this program's protocol
  Message::DefaultMessenger()->RemovePrinters(STANDARD_TYPE(Message_Printer));

  auto t = Clock::now();
  Handle(TDocStd_Document) doc; XCAFApp_Application::GetApplication()->NewDocument("MDTV-XCAF", doc);
  STEPCAFControl_Reader r; r.SetColorMode(true); r.SetNameMode(false); r.SetLayerMode(false); r.SetPropsMode(false); r.SetGDTMode(false); r.SetMatMode(false); r.SetViewMode(false);
  Interface_Static::SetCVal("xstep.cascade.unit", "MM");
  if (r.ReadFile(in.c_str()) != IFSelect_RetDone) { say("could not read %s as STEP", in.c_str()); return 3; }
  say("TIME read %.0f", since(t)); t = Clock::now();
  // The reader heals each solid as it takes it out, one after another: most of a big file's time. It takes them out unhealed here, and
  // they are healed below, several at once, with the reader's own parameters.
  r.ChangeReader().SetShapeProcessFlags(ShapeProcess::OperationsFlags());
  if (!r.Transfer(doc)) { say("could not take the shapes out of %s", in.c_str()); return 3; }
  XSAlgo_ShapeProcessor::ParameterMap params = r.ChangeReader().GetShapeFixParameters();
  ShapeProcess::OperationsFlags ops; ops.set(ShapeProcess::FixShape);
  say("TIME transfer %.0f", since(t)); t = Clock::now();

  // the leaves, and the distinct solids they show (an instanced part is healed and meshed once)
  std::vector<Leaf> leaves; std::deque<Solid> solids; std::unordered_map<const void*, size_t> solid_ix;
  size_t faces = 0, plain = 0;
  for (XCAFPrs_DocumentExplorer ex(doc, XCAFPrs_DocumentExplorerFlags_OnlyLeafNodes); ex.More(); ex.Next()) {
    const XCAFPrs_DocumentNode& n = ex.Current();
    TopoDS_Shape s = XCAFDoc_ShapeTool::GetShape(n.RefLabel);
    if (s.IsNull()) continue;
    TopExp_Explorer has(s, TopAbs_FACE);
    if (!has.More()) {
      if (!free_edges) continue;
      TopExp_Explorer has_edge(s, TopAbs_EDGE, TopAbs_FACE);
      if (!has_edge.More()) continue;
    }
    auto k = solid_ix.find(s.TShape().get());
    size_t ix;
    if (k == solid_ix.end()) {
      ix = solids.size(); solid_ix[s.TShape().get()] = ix; solids.emplace_back();
      Solid& so = solids.back(); so.raw = s.Located(TopLoc_Location()); so.label = n.RefLabel;
      for (TopExp_Explorer f(s, TopAbs_FACE); f.More(); f.Next()) so.faces++;
      faces += so.faces; face_colours(so);
    } else ix = k->second;
    // the leaf's own colour, else a tint (as FreeCAD's script: one a solid without a colour, in turn)
    Colour tint = has_colour(n.Style) ? surface(n.Style) : palette(PAL[plain++ % 6]);
    leaves.push_back(Leaf{n.Location, ix, tint});
    // --fine: a solid with a leaf in the box is meshed finer (the part the person zoomed in on)
    if (fine) {
      // its box; an unhealed solid's can fail (an arc of no length) or come out open (unbounded, every axis +-1e100, which meets any box): then its vertices' box
      Bnd_Box bb; TopoDS_Shape at = s.Located(n.Location); try { BRepBndLib::Add(at, bb, false); } catch (Standard_Failure const&) { bb.SetVoid(); }
      if (bb.IsOpen() || bb.IsVoid()) { bb.SetVoid(); for (TopExp_Explorer v(at, TopAbs_VERTEX); v.More(); v.Next()) bb.Add(BRep_Tool::Pnt(TopoDS::Vertex(v.Current()))); }
      if (!bb.IsVoid()) { double x0, y0, z0, x1, y1, z1; bb.Get(x0, y0, z0, x1, y1, z1);
        if (x1 >= fine_box[0] && x0 <= fine_box[3] && y1 >= fine_box[1] && y0 <= fine_box[4] && z1 >= fine_box[2] && z0 <= fine_box[5]) {
          solids[ix].fine = true;
          Bnd_Box seen; seen.Update(fine_box[0], fine_box[1], fine_box[2], fine_box[3], fine_box[4], fine_box[5]); solids[ix].nearby.push_back(seen.Transformed(n.Location.Transformation().Inverted())); } }
    }
  }
  if (leaves.empty()) { say("no surfaces in %s", in.c_str()); return 1; }
  // A single leaf becomes ready with the final GLB. A viewer gains nothing from a second copy.
  if (leaves.size() == 1 && std::getenv("BACKPLANE_STEP_PROGRESSIVE")) parts.clear();
  if (!parts.empty()) say("OF %zu %zu", leaves.size(), faces);
  if (fine) { size_t nf = 0; for (auto& so : solids) nf += so.fine; say("FINE %zu", nf); }

  // Two solids that share a face cannot be healed or meshed at once (the face is one): then each is worked on as a copy of its topology.
  bool shared = false;
  if (solids.size() > 1) {
    std::unordered_map<const void*, size_t> seen; size_t k = 0;
    for (auto& s : solids) { for (TopExp_Explorer f(s.raw, TopAbs_FACE); f.More() && !shared; f.Next()) shared = seen.emplace(f.Current().TShape().get(), k).first->second != k; if (shared) break; k++; }
  }
  Limits lim, close;
  if (relative && !full) {
    Bnd_Box b; for (auto& l : leaves) for (TopExp_Explorer v(solids[l.solid].raw.Located(l.at), TopAbs_VERTEX); v.More(); v.Next()) b.Add(BRep_Tool::Pnt(TopoDS::Vertex(v.Current())));
    if (!b.IsVoid()) { const double d = std::sqrt(b.SquareExtent()); lim.sag = d * SAG; lim.least = d * LEAST; }
    if (fine) { const double d = std::hypot(fine_box[3] - fine_box[0], fine_box[4] - fine_box[1], fine_box[5] - fine_box[2]); close.sag = std::min(lim.sag, d * SAG); close.least = std::min(lim.least, d * LEAST); }
  }
  ShapeProcess_OperLibrary::Init();  // the healing operators' registry, filled once before any worker reads it
  const unsigned cores = std::max(1u, std::thread::hardware_concurrency());
  // --relative: the linear deflection is a share of each edge's size (OpenCascade's relative mode), so a small hole is as round as a big one
  IMeshTools_Parameters p; p.Deflection = linear; p.Angle = angular; p.Relative = relative;
  // the work: each solid, a big one in runs of its faces. A loose edge belongs to no face: with --free-edges, solids stay whole.
  struct Job { size_t solid; int chunk; size_t faces; };
  std::vector<Job> jobs;
  for (size_t i = 0; i < solids.size(); i++) {
    Solid& s = solids[i];
    if (cores > 1 && !free_edges && s.faces >= 2 * CHUNK) split(s);
    s.left = std::max<size_t>(1, s.chunks.size()); s.healed.resize(s.left);
    if (s.chunks.empty()) jobs.push_back({i, -1, s.faces});
    else for (size_t k = 0; k < s.chunks.size(); k++) jobs.push_back({i, (int)k, (size_t)s.chunks[k].NbChildren()});
  }
  // each one's faces in parallel too when there are fewer than cores
  p.InParallel = jobs.size() < cores;
  std::vector<char> meshed(solids.size(), 0);
  std::mutex mu; std::condition_variable cv;
  // what the workers read: it lives as long as they do. The biggest first: the longest finishes soonest.
  std::stable_sort(jobs.begin(), jobs.end(), [&](const Job& a, const Job& b) { return a.faces != b.faces ? a.faces > b.faces : solids[a.solid].faces > solids[b.solid].faces; });
  std::atomic<size_t> next{0};
  auto work = [&] {
    for (size_t k; (k = next.fetch_add(1)) < jobs.size();) {
      const Job& j = jobs[k]; Solid& s = solids[j.solid];
      FaceColours now;
      IMeshTools_Parameters sp = p; if (s.fine) { sp.Deflection = fine_linear; sp.Angle = fine_angular; if (fine_min > 0) sp.MinSize = fine_min; }
      auto made = [&](TopoDS_Shape raw, bool copy) {
        FaceColours copied; const FaceColours* of = &s.raw_colour;
        if (copy) {
          BRepBuilderAPI_Copy c(raw, Standard_False, Standard_False);
          if (!s.raw_colour.empty()) { of = &copied; for (TopExp_Explorer f(raw, TopAbs_FACE); f.More(); f.Next()) { auto q = s.raw_colour.find(f.Current().TShape().get()); if (q != s.raw_colour.end()) copied[c.ModifiedShape(f.Current()).TShape().get()] = q->second; } }
          raw = c.Shape();
        }
        TopoDS_Shape h = heal(raw, *of, now, params, ops);
        mesh(h, sp, s.size, Seen{lim, close, linear, angular, s.nearby});
        return h;
      };
      TopoDS_Shape h;
      if (j.chunk < 0) h = made(s.raw, shared);
      else {
        // The healer can lose faces of a run where more than two meet at an edge (touching solder balls): then each face goes alone.
        const TopoDS_Shape& run = s.chunks[j.chunk]; h = made(run, true);
        size_t in = 0, kept = 0; bool bare = false;
        for (TopExp_Explorer f(run, TopAbs_FACE); f.More(); f.Next()) in++;
        for (TopExp_Explorer f(h, TopAbs_FACE); f.More(); f.Next()) { TopLoc_Location l; kept++; bare |= BRep_Tool::Triangulation(TopoDS::Face(f.Current()), l).IsNull(); }
        if (kept < in || bare) {
          BRep_Builder bb; TopoDS_Compound c; bb.MakeCompound(c); now.clear();
          for (TopExp_Explorer f(run, TopAbs_FACE); f.More(); f.Next()) { TopoDS_Shell one; bb.MakeShell(one); bb.Add(one, f.Current()); bb.Add(c, made(one, true)); }
          h = c;
        }
      }
      { std::lock_guard<std::mutex> g(mu); s.healed[std::max(0, j.chunk)] = h; s.colour.insert(now.begin(), now.end()); }
      if (s.left.fetch_sub(1) > 1) continue;
      if (!s.chunks.empty() && s.raw.ShapeType() == TopAbs_SOLID) s.inside_out = volume(s.healed) < 0;
      std::lock_guard<std::mutex> g(mu); meshed[j.solid] = 1; cv.notify_all();
    }
  };
  std::vector<std::thread> workers;
  const unsigned nw = (unsigned)std::min<size_t>(cores, jobs.size());
  for (unsigned w = 0; w < nw; w++) workers.emplace_back(work);

  // the stream: each leaf whose solid is meshed, in batches; the whole model at the end
  Model all; size_t sent = 0, batch_no = 0;
  std::vector<Placed> placed, batch_placed; std::vector<size_t> placed_leaves;  // `placed_leaves`: the leaves `placed` stands for
  std::vector<bool> out_yet(leaves.size(), false);
  auto t_first = Clock::now(); bool first = true;
  Model batch; size_t batch_leaves = 0; auto batch_t = Clock::now();
  auto flush = [&](bool force) {
    if (batch_leaves == 0) return;
    size_t bt = batch.tris(); for (auto& p : batch_placed) bt += p.tris();
    if (!force && bt < 20000 && since(batch_t) < 60) return;
    char name[32]; snprintf(name, sizeof name, "%04zu.glb", batch_no++);
    std::string path = parts + "/" + name;
    if (write_glb(batch, batch_placed, path, name)) { say("PART %zu %zu %s", bt, batch_leaves, path.c_str()); if (first) { say("TIME first %.0f", since(t_first)); first = false; } }
    batch = Model(); batch_placed.clear(); batch_leaves = 0; batch_t = Clock::now();
  };
  while (sent < leaves.size()) {
    std::vector<size_t> ready;
    { std::unique_lock<std::mutex> g(mu);
      cv.wait_for(g, std::chrono::milliseconds(40), [&] { for (size_t i = 0; i < leaves.size(); i++) if (!out_yet[i] && meshed[leaves[i].solid]) return true; return false; });
      for (size_t i = 0; i < leaves.size(); i++) if (!out_yet[i] && meshed[leaves[i].solid]) { out_yet[i] = true; ready.push_back(i); } }
    // a solid's leaves are ready together: the ones of one colour are its triangles once and their places (for the hub, which asks
    // for `--parts`; any other caller gets one flat mesh)
    std::map<std::pair<size_t, uint64_t>, std::vector<size_t>> same;
    for (size_t i : ready) same[{leaves[i].solid, key_of(leaves[i].tint)}].push_back(i);
    for (size_t i : ready) {
      const Solid& so = solids[leaves[i].solid]; const auto& of = same[{leaves[i].solid, key_of(leaves[i].tint)}];
      sent++; if (!parts.empty()) batch_leaves++;
      if (parts.empty() || flat || of.size() == 1) { add_leaf(all, leaves[i], so, free_edges, linear, angular); if (!parts.empty()) add_leaf(batch, leaves[i], so, free_edges, linear, angular); continue; }
      placed_leaves.push_back(i);
      if (i != of[0]) continue;
      Placed p; add_leaf(p.m, Leaf{TopLoc_Location(), leaves[i].solid, leaves[i].tint}, so, free_edges, linear, angular);
      for (size_t k : of) p.at.push_back(leaves[k].at.Transformation());
      if (!parts.empty()) batch_placed.push_back(p);
      placed.push_back(std::move(p));
    }
    if (!parts.empty()) flush(sent == leaves.size());
  }
  for (auto& w : workers) w.join();
  say("TIME heal+mesh %.0f", since(t)); t = Clock::now();
  std::string base = in.substr(in.find_last_of("/\\") + 1);
  size_t tris = all.tris(); for (auto& p : placed) tris += p.tris();
  if (tris > MOST_PLACED) { placed.clear(); for (size_t i : placed_leaves) add_leaf(all, leaves[i], solids[leaves[i].solid], free_edges, linear, angular); }
  size_t lines = all.lines(); for (auto& p : placed) lines += p.m.lines() * p.at.size();
  if (tris == 0 && (!free_edges || lines == 0)) { say("could not mesh %s (no triangles)", in.c_str()); return 1; }
  if (!write_glb(all, placed, out, base)) { say("could not write %s", out.c_str()); return 1; }
  say("TIME write %.0f", since(t));
  say("TRIS %zu", tris);
  if (free_edges) say("LINES %zu", lines);
  // done: the document's teardown takes a fifth of a second on a board and changes nothing on disk
  fflush(stdout); std::_Exit(0);
}
