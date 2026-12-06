import CoreMIDI

/// Every connected MIDI controller: its messages go to the core, and button lights go back to it.
final class Midi {
    private var client = MIDIClientRef()
    private var lights = MIDIPortRef()
    /// One input port per controller, so each message arrives with its controller's name.
    private var open: [MIDIEndpointRef: (port: MIDIPortRef, name: String)] = [:]

    func start() {
        MIDIClientCreateWithBlock("bummybend" as CFString, &client) { [weak self] note in
            // a controller was plugged in or unplugged
            if note.pointee.messageID == .msgSetupChanged {
                DispatchQueue.main.async { self?.refresh() }
            }
        }
        MIDIOutputPortCreate(client, "lights" as CFString, &lights)
        refresh()
    }

    private func refresh() {
        let present = (0..<MIDIGetNumberOfSources()).map(MIDIGetSource)
        for (source, was) in open where !present.contains(source) {
            MIDIPortDispose(was.port)
            open[source] = nil
        }
        for source in present where open[source] == nil {
            var text: Unmanaged<CFString>?
            MIDIObjectGetStringProperty(source, kMIDIPropertyDisplayName, &text)
            let given = text?.takeRetainedValue() as String? ?? ""
            let name = given.isEmpty ? "MIDI \(source)" : given
            var port = MIDIPortRef()
            let made = MIDIInputPortCreateWithProtocol(client, name as CFString, ._1_0, &port) { events, _ in
                Self.receive(events, from: name)
            }
            if made == noErr && MIDIPortConnectSource(port, source, nil) == noErr {
                open[source] = (port, name)
            }
        }
        bummy_info("midi", open.values.map { $0.name + "\n" }.sorted().joined())
    }

    /// CoreMIDI delivers Universal MIDI Packets; the core takes the plain MIDI 1.0 bytes they carry.
    private static func receive(_ events: UnsafePointer<MIDIEventList>, from name: String) {
        var bytes: [UInt8] = []
        for packet in events.unsafeSequence() {
            let words = UnsafeRawPointer(packet).advanced(by: MemoryLayout<MIDIEventPacket>.offset(of: \.words)!).assumingMemoryBound(to: UInt32.self)
            var i = 0
            while i < Int(packet.pointee.wordCount) {
                let word = words[i]
                let kind = Int(word >> 28)
                if kind == 2 {
                    // a MIDI 1.0 channel message: status, data, data
                    let status = UInt8(word >> 16 & 0xFF)
                    bytes += [status, UInt8(word >> 8 & 0x7F)]
                    if status & 0xE0 != 0xC0 { // program change and channel pressure carry one data byte
                        bytes.append(UInt8(word & 0x7F))
                    }
                }
                i += [1, 1, 1, 2, 2, 4, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4][kind] // words in a packet of this kind
            }
        }
        if !bytes.isEmpty {
            bummy_midi(name, bytes, bytes.count)
        }
    }

    /// Send a 3-byte message (a button light) to every controller.
    func send(_ msg: [UInt8]) {
        var list = MIDIEventList()
        let packet = MIDIEventListInit(&list, ._1_0)
        let word = 0x2000_0000 | UInt32(msg[0]) << 16 | UInt32(msg[1]) << 8 | UInt32(msg[2])
        _ = MIDIEventListAdd(&list, MemoryLayout<MIDIEventList>.size, packet, 0, 1, [word])
        for i in 0..<MIDIGetNumberOfDestinations() {
            MIDISendEventList(lights, MIDIGetDestination(i), &list)
        }
    }
}
