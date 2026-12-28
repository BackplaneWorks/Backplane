// SolidCraft Web scans a flat OPFS directory at startup. Give each referenced STEP
// a private name and rewrite only the staged XML, leaving project bytes untouched.
export async function stageStepXml(bytes, path, prefix, stage) {
  const xml = new DOMParser().parseFromString(new TextDecoder().decode(bytes), "application/xml");
  if (xml.querySelector("parsererror") || xml.doctype) throw new Error("Invalid STEP XML assembly");
  const dir = path.slice(0, path.lastIndexOf("/") + 1);
  const parts = new Map();
  for (const el of xml.getElementsByTagNameNS("*", "*")) {
    if (!["Id", "Identifier", "ExternalId", "SourceId"].includes(el.localName)) continue;
    // An assembly can name products and representations after the file too.
    // Only rewrite file locations, preserving display names and product identifiers.
    let owner = el.parentElement;
    while (owner && ["Id", "Identifier"].includes(owner.localName)) owner = owner.parentElement;
    if (!owner || !["ExternalItem", "FileLocationIdentification", "File", "DigitalFile"].includes(owner.localName)) continue;
    if (["File", "DigitalFile"].includes(owner.localName) &&
        [...owner.children].some(child => ["Locations", "FileLocations"].includes(child.localName))) continue;
    const attr = el.hasAttribute("id");
    if (!attr && el.childElementCount) continue;
    const name = (attr ? el.getAttribute("id") : el.textContent).trim();
    if (!/\.ste?p$/i.test(name)) continue;
    const file = name.replace(/^\.\//, "");
    if (/[\\/:]/.test(file)) throw new Error("Open STEP XML with nested part paths on the desktop");
    if (!parts.has(file)) {
      if (parts.size >= 200) throw new Error("Open assemblies with over 200 files on the desktop");
      const temp = prefix + parts.size + ".step";
      await stage(temp, dir + file);
      parts.set(file, temp);
    }
    if (attr) el.setAttribute("id", parts.get(file));
    else el.textContent = parts.get(file);
  }
  return new TextEncoder().encode(new XMLSerializer().serializeToString(xml));
}
