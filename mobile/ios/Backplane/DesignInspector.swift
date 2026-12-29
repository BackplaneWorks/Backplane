import SwiftUI

struct DesignNote: Identifiable {
    let id = UUID()
    var parent = ""
    var x = 0.0
    var y = 0.0
}

struct DesignSearch: View {
    let submit: (DesignFocus) -> Void
    @State private var value = ""
    @State private var field = "ref"
    @FocusState private var active: Bool
    @Environment(\.dismiss) private var dismiss
    private var query: String { value.trimmingCharacters(in: .whitespacesAndNewlines) }
    var body: some View {
        NavigationStack {
            Form {
                Picker(Tr.k("common.search"), selection: $field) {
                    Text(Tr.k("viewer.field.ref").uppercased()).tag("ref")
                    Text(Tr.k("viewer.field.net").uppercased()).tag("net")
                }.pickerStyle(.segmented)
                TextField(Tr.k("common.search"), text: $value).focused($active)
                    .autocorrectionDisabled().textInputAutocapitalization(.never)
                    .submitLabel(.search).onSubmit { go() }.accessibilityIdentifier("design.query")
                Button(Tr.k("gpui.f.locate")) { go() }.disabled(query.isEmpty).accessibilityIdentifier("design.locate")
            }
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(Tr.k("common.cancel")) { dismiss() } } }
            .onAppear { active = true }
        }.presentationDetents([.medium, .large])
    }
    private func go() {
        guard !query.isEmpty else { return }
        submit(DesignFocus(name: field, value: field == "ref" ? query.uppercased() : query))
        dismiss()
    }
}

struct DesignInspector: View {
    let info: String
    let source: String
    var onOpenSheet: (() -> Void)? = nil
    let focus: (DesignFocus?) -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(Tr.t("PICKED")).dmono(12, bold: true).foregroundStyle(BackplaneDesign.accent)
                Spacer()
                Button { focus(nil) } label: { Image(systemName: "xmark").frame(width: 44, height: 44) }
                    .accessibilityLabel(Tr.k("common.close")).accessibilityIdentifier("data.viewer.info.close")
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(Array(DPick.rows(info).filter { $0.0 != "datasheet" }.enumerated()), id: \.offset) { _, row in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            if !row.0.isEmpty { Text(Tr.t(row.0)).foregroundStyle(.secondary).frame(width: 80, alignment: .leading) }
                            if ["ref", "symbol", "net", "g"].contains(row.0) {
                                Button {
                                    let field = row.0 == "symbol" ? "ref" : row.0
                                    focus(DesignFocus(name: field, value: row.1, source: source))
                                } label: {
                                    HStack {
                                        Text(row.1).multilineTextAlignment(.leading)
                                        Image(systemName: "scope")
                                    }.frame(minHeight: 44)
                                }.accessibilityIdentifier("design.probe." + row.0)
                            } else { Text(row.1).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
                        }.font(.system(.footnote, design: .monospaced)).accessibilityIdentifier("data.viewer.info.row")
                    }
                    if let onOpenSheet {
                        Button(action: onOpenSheet) {
                            Label(Tr.k("viewer.sheet.open"), systemImage: "arrow.right.square").frame(minHeight: 44)
                        }
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(BackplaneDesign.accent)
                        .accessibilityIdentifier("data.viewer.info.open_sheet")
                    }
                    // the datasheet and a search for the part (issue #2581), in the system browser
                    let links = DPick.links(info)
                    if !links.isEmpty {
                        HStack(spacing: 16) {
                            ForEach(Array(links.enumerated()), id: \.offset) { _, l in
                                Link(destination: l.1) { Label(l.0 ? Tr.k("gpui.c.card.datasheet") : Tr.k("gpui.c.card.search.part"), systemImage: l.0 ? "doc.text" : "magnifyingglass").frame(minHeight: 44) }
                                    .accessibilityIdentifier(l.0 ? "data.viewer.info.datasheet" : "data.viewer.info.search")
                            }
                        }.font(.footnote)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(.bottom, 10)
            }
        }.padding(.horizontal, 12).background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card))
            .overlay(RoundedRectangle(cornerRadius: DRadius.card).stroke(BackplaneDesign.line))
            .accessibilityElement(children: .contain).accessibilityIdentifier("data.viewer.info")
    }
}
