import SwiftUI

struct SessionActions: View {
    let model: Model
    let ref: SessionRef

    var body: some View {
        let pinned = model.row(ref)?.pinned ?? false
        Button(.rename, systemImage: "pencil") { model.renaming = ref }
        Button(pinned ? .unpin : .pin, systemImage: pinned ? "pin.slash" : "pin") { model.setPinned(ref, !pinned) }
        Button(.resetName, systemImage: "arrow.counterclockwise") { model.rename(ref, to: nil) }
        Divider()
        Button(.stopSession, systemImage: "stop.circle", role: .destructive) { model.askStop(ref) }
    }
}

struct Alerts: View {
    let model: Model
    @State private var draft = ""
    @State private var stoppingName = ""

    var body: some View {
        Color.clear
            .pairFailureAlert(model, shown: !model.showPair)
            .alert(Text(.renameSession), isPresented: shown(\.renaming), presenting: model.renaming) { ref in
                TextField(.sessionName, text: $draft)
                Button(role: .cancel) {}
                Button(.save) { model.rename(ref, to: draft) }
            }
            .alert(Text(.stopTitle(session: stoppingName)), isPresented: stopAsked, presenting: model.stopping) { stopping in
                Button(role: .cancel) {}
                Button(.stop, role: .destructive) { model.stop(stopping) }
            } message: { stopping in
                if worksInBackground(model.row(stopping.ref)?.agent) {
                    Text(.stopBackgroundMessage)
                } else {
                    Text(.stopMessage)
                }
            }
            .onChange(of: model.renaming) { _, ref in
                if let ref {
                    draft = model.row(ref)?.name ?? ""
                }
            }
            .onChange(of: model.stopping) { _, stopping in
                if let stopping {
                    stoppingName = model.row(stopping.ref)?.name ?? ""
                }
            }
    }

    private func shown(_ key: ReferenceWritableKeyPath<Model, SessionRef?>) -> Binding<Bool> {
        Binding(get: { model[keyPath: key] != nil }, set: { if !$0 { model[keyPath: key] = nil } })
    }

    private var stopAsked: Binding<Bool> {
        Binding(get: { model.stopping != nil }, set: { if !$0 { model.stopping = nil } })
    }
}
