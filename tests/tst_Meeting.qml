pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import QtCore
import "../qml"
import "../qml/components" as UI

Item {
    id: root
    width: 900
    height: 600

    QtObject {
        id: stub
        property int heightLimit
        property string sent
        property string reaction
        property int chimes
        property string copied
        property string copiedCode
        property int reentries
        function room_link(address, name) { return address.split(/[?#]/)[0] }
        function copy_link(address, code) { copied = address; copiedCode = code }
        function rejoin() { ++reentries }
        property int polls
        property var rttChanges
        function share_rtt(enabled) { rttChanges.push(enabled) }
        property bool preparingShare
        function prepare_share(active) { preparingShare = active }
        function share(enabled) { update("share", enabled ? "pending" : "off") }
        function pause_screen(paused) { update("share", paused ? "paused" : "on") }
        function stats() { ++polls }
        signal update(string kind, string data)
        function chat_sound() { ++chimes }
        function copy_diagnostics(text) { copied = text }
        function chat(message) { sent = message }
        function react(id, emoji) { reaction = id + emoji }
        function quality(height) { heightLimit = height }
        function join() { update("joined", "demo") }
    }
    Session { id: room; backend: stub }
    SignalSpy { id: warnings; target: room; signalName: "warning" }
    SignalSpy { id: saveRequests; target: room; signalName: "saveDiagnosticsRequested" }
    Component {
        id: meeting
        Meeting { width: 900; height: 600; session: room }
    }
    Component { id: preview; TilesPreview {} }

    TestCase {
        name: "MeetingMotion"
        when: windowShown

        function init() {
            stub.chimes = 0
            stub.copied = ""
            stub.copiedCode = ""
            stub.reentries = 0
            warnings.clear()
            saveRequests.clear()
            stub.polls = 0
            stub.rttChanges = []
            room.book.storage = StandardPaths.writableLocation(StandardPaths.TempLocation)
                + "/jitsi-quality-" + Date.now() + ".ini"
            room.join("https://meet.example/demo", "Аня", "")
            room.participant({key: "guest", name: "Ева", mic: false, camera: false})
        }

        function cleanup() {
            stub.update("end", "")
        }

        function test_shareRttOnlyForThisMeeting() {
            const view = createTemporaryObject(meeting, root)
            const tools = findChild(view, "meetingTools")
            tools.click()
            const toggle = findChild(tools, "shareRtt")
            verify(!!toggle, "RTT sharing switch")
            verify(!toggle.checked)
            stub.update("stats", '{"streams":[],"rtt":58}')
            compare(tools.rtt, "58 мс")
            compare(stub.rttChanges, [])
            toggle.click()
            compare(stub.rttChanges, [true])
            stub.update("reconnecting", '[1,"xmpp-transport"]')
            stub.update("rejoined", '["guest"]')
            verify(toggle.checked)
            toggle.click()
            compare(stub.rttChanges, [true, false])
            toggle.click()
            stub.update("end", "")
            room.join("https://meet.example/new", "Аня", "")
            verify(!toggle.checked)
            compare(stub.rttChanges, [true, false, true])
        }

        function test_copyDiagnostics() {
            const view = createTemporaryObject(meeting, root)
            const tools = findChild(view, "meetingTools")
            const stream = {key: "guest", ssrc: 8675309, packets: 10, lost: 1, bytes: 3900, jitter: 12}
            const report = {rtt: 45, ice: "UdpRelay", streams: [stream], secret: "password",
                send: {codec: "H.264 / nvh264enc", loss: 16.40625, height: 720, fps: 15,
                    kbps: 692, target: 675, encodeMs: 2, uplink: 45, viewers: 100, peakKB: 36}}
            stub.update("stats", JSON.stringify(report))
            stub.update("media-reset", "ice=UdpRelay cause=ice-failed connectedMs=4800")
            stub.update("stats", '{"streams":[],"rtt":52}')
            compare(stub.copied, "")
            tools.click()
            const button = findChild(tools, "copyDiagnostics")
            verify(!!button, "Copy diagnostics button")
            button.click()
            const log = stub.copied
            for (const field of ["Jitsi Native", "45", "UdpRelay", "16.4", "nvh264enc", "675", "reset", "ice-failed", "52"])
                verify(log.includes(field), field)
            for (const field of ["Ева", "Аня", "guest", "8675309", "password", "demo"])
                verify(!log.includes(field), field)
            for (let i = 0; i < 130; ++i)
                tools.updateStats({streams: [], rtt: 70}, Date.now() + i * 1000)
            button.click()
            verify(!stub.copied.includes("nvh264enc"))
            verify(stub.copied.split("\n").length <= 123)
            stub.update("end", "")
            verify(room.diagnostics.length > 0)
            room.join("https://meet.example/new", "Аня", "")
            compare(room.diagnostics.length, 2)
            verify(room.diagnostics[0].includes("Загрузка настроек"))
            verify(!room.diagnosticText().includes("rttMs=70"))
        }

        function test_invitationMismatchWarnsWithoutInterrupting() {
            stub.update("end", "")
            room.join("https://meet.example/demo?jwt=private#jn-meeting=0123abcdef", "Аня", "")
            stub.update("meeting-code", "0123abcdef")
            compare(warnings.count, 0)
            stub.update("meeting-code", "9876543210")
            stub.update("meeting-code", "9876543210")
            compare(warnings.count, 1)
            verify(warnings.signalArguments[0][0].includes("другая встреча"))
            verify(room.joined && !room.reconnecting)
            compare(stub.reentries, 0)
            verify(room.diagnosticText().includes("expected=0123abcdef actual=9876543210"))
            verify(!room.diagnosticText().includes("private"))
            const view = createTemporaryObject(meeting, root)
            findChild(view, "copyInvitation").click()
            compare(stub.copied, "https://meet.example/demo")
            compare(stub.copiedCode, "9876543210")
            stub.update("end", "")
            room.join("https://meet.example/demo", "Аня", "")
            stub.update("meeting-code", "aaaaaaaaaa")
            compare(warnings.count, 1)
        }

        function test_invitationFragments_data() {
            return [
                {tag: "after", suffix: "#jn-meeting=0123abcdef#extra", expected: "0123abcdef"},
                {tag: "before", suffix: "#extra#JN-MEETING=0123ABCDEF", expected: "0123abcdef"},
                {tag: "firstValid", suffix: "#jn-meeting=bad#jn-meeting=0123abcdef#jn-meeting=1111111111", expected: "0123abcdef"},
                {tag: "tooLong", suffix: "#jn-meeting=0123abcdef0#extra", expected: ""},
                {tag: "query", suffix: "?jn-meeting=0123abcdef#extra", expected: ""}
            ]
        }

        function test_invitationFragments(data) {
            stub.update("end", "")
            room.join("https://meet.example/demo" + data.suffix, "Аня", "")
            stub.update("meeting-code", "9876543210")
            compare(warnings.count, data.expected ? 1 : 0)
            compare(room.expectedMeeting, data.expected)
            verify(room.joined && !room.reconnecting)
        }

        function test_manualRejoin() {
            const view = createTemporaryObject(meeting, root)
            const tools = findChild(view, "meetingTools")
            tools.click()
            const button = findChild(tools, "rejoinMeeting")
            verify(!!button && button.enabled)
            button.click()
            const confirm = findChild(tools, "confirmRejoin")
            tryVerify(() => confirm.visible)
            confirm.reject()
            compare(stub.reentries, 0)
            tools.click()
            button.click()
            tryVerify(() => confirm.visible)
            findChild(confirm, "acceptRejoin").click()
            compare(stub.reentries, 1)
            verify(room.diagnosticText().includes("manual-rejoin"))
            stub.update("reconnecting", '[1,"xmpp-transport"]')
            verify(!button.enabled)
        }

        function test_diagnosticsKeepMeetingCode() {
            stub.update("xmpp", "WebSocket")
            stub.update("meeting-code", "abcd012345")
            for (let i = 0; i < 125; ++i)
                room.recordDiagnostic(Date.now(), "sample")
            verify(room.diagnosticText().includes("xmpp=WebSocket"))
            verify(room.diagnosticText().includes("meeting=abcd012345"))
            stub.update("diagnostic", "webrtc recovered-before-reset")
            verify(room.diagnosticText().includes("webrtc recovered-before-reset"))
            verify(!room.reconnecting)
            stub.update("media-reset", "ice=Auto cause=ice-failed connectedMs=173326")
            stub.update("reconnecting", '[2,"xmpp-transport"]')
            compare(room.reconnectAttempt, 2)
            stub.update("rejoined", "[]")
            stub.update("xmpp", "BOSH")
            verify(room.diagnosticText().includes("cause=ice-failed connectedMs=173326"))
            verify(room.diagnosticText().includes("reset reconnect cause=xmpp-transport attempt=2 xmpp=WebSocket"))
            stub.update("meeting-code", "9876543210")
            compare(warnings.count, 1)
            verify(room.diagnosticText().includes("expected=abcd012345 actual=9876543210"))
            stub.update("end", "")
            verify(room.diagnosticText().includes("xmpp=BOSH"))
            verify(room.diagnosticText().includes("meeting=9876543210"))
            room.join("https://meet.example/new", "Аня", "")
            verify(!room.diagnosticText().includes("9876543210"))
            verify(!room.diagnosticText().includes("BOSH"))
            compare(saveRequests.count, 0)
        }

        function test_diagnosticsWithoutMedia() {
            stub.update("end", "")
            room.join("https://meet.example/demo", "Аня", "")
            stub.update("status", "В комнате")
            stub.update("meeting-start", String(Date.now() - 15000))
            const view = createTemporaryObject(meeting, root)
            const tools = findChild(view, "meetingTools")
            tools.click()
            const copy = findChild(tools, "copyDiagnostics")
            const save = findChild(tools, "saveDiagnostics")
            verify(copy.enabled && save.enabled, "Diagnostics before the first WebRTC report")
            copy.click()
            verify(stub.copied.includes("joined participants=1"))
            verify(/joinMs=\d+/.test(stub.copied))
            verify(stub.copied.includes("В комнате"))
            verify(stub.copied.includes("serverAgeS=15"))
            verify(!stub.copied.includes("demo") && !stub.copied.includes("Аня"))
            room.participant({key: "guest", name: "Ева", mic: false, camera: false})
            copy.click()
            verify(stub.copied.includes("participants=2"))
            verify(!stub.copied.includes("Ева"))
        }

        function test_saveDiagnostics() {
            verify(saveRequests.valid)
            const view = createTemporaryObject(meeting, root)
            const tools = findChild(view, "meetingTools")
            tools.click()
            const save = findChild(tools, "saveDiagnostics")
            verify(!!save && save.enabled)
            findChild(tools, "copyDiagnostics").click()
            compare(saveRequests.count, 0)
            save.click()
            compare(saveRequests.count, 1)
            const [file, snapshot] = saveRequests.signalArguments[0]
            verify(file.toString().endsWith(".txt"))
            stub.update("stats", '{"streams":[],"rtt":120}')
            compare(snapshot, stub.copied)
            compare(saveRequests.count, 1)
        }

        function test_resetClearsStatsPanel() {
            const view = createTemporaryObject(meeting, root)
            const tools = findChild(view, "meetingTools")
            tools.click()
            stub.update("stats", JSON.stringify({rtt: 48, streams: [{key: "guest", kind: "audio", ssrc: 2,
                packets: 70, lost: 2, bytes: 3900}]}))
            compare(tools.streams.length, 1)
            stub.update("media-reset", "ice=Auto cause=ice-failed connectedMs=4209")
            compare(tools.streams.length, 0)
            compare(tools.rtt, "-")
            verify(room.diagnosticText().includes("rttMs=48"))
        }

        function test_receiveLossDetails() {
            const view = createTemporaryObject(meeting, root)
            const tools = findChild(view, "meetingTools")
            const audio = {key: "guest", kind: "audio", ssrc: 8675309, packets: 70, lost: 2, bytes: 3900}
            const video = {key: "guest", kind: "camera", ssrc: 12345, packets: 900, lost: 0, bytes: 50000}
            const report = {ice: "UdpRelay", streams: [audio, video]}
            const now = Date.now()
            tools.updateStats(report, now)
            audio.packets += 34
            audio.lost += 5
            video.packets += 990
            video.lost += 10
            tools.updateStats(report, now + 1000)
            const log = room.diagnosticText()
            verify(log.includes("rxLoss%=12.8") && log.includes("rxLost=audio:5/39"))
            verify(!log.includes("8675309") && !log.includes("guest"))
            stub.update("media-reset", "")
            tools.updateStats(report, now + 2000)
            verify(!room.diagnostics[room.diagnostics.length - 1].includes("rxLost="))
        }

        function test_networkLevels() {
            const view = createTemporaryObject(meeting, root)
            const guest = findChild(view, "tile-guest")
            const local = findChild(view, "tile-local")
            const tools = findChild(view, "meetingTools")
            verify(!!guest && !!local && !!tools)
            const meter = findChild(guest, "networkLevel")
            const own = findChild(local, "networkLevel")
            verify(!!meter && !!own)
            tryVerify(() => stub.polls > 0)
            const stream = {key: "guest", ssrc: 12, packets: 900, lost: 100, bytes: 3900, jitter: 12}
            const video = {key: "guest", ssrc: 13, packets: 0, bytes: 0, lost: 0, jitter: 5}
            const report = {rtt: 61, streams: [stream, video]}
            stub.update("stats", JSON.stringify(report))
            compare(own.level, 4)
            compare(meter.level, 0)
            const now = Date.now()
            stream.packets += 100
            tools.updateStats(report, now + 1000)
            compare(meter.level, 4)
            stream.packets += 90
            stream.lost += 10
            video.packets += 1000
            tools.updateStats(report, now + 2000)
            compare(meter.level, 1)
            compare(meter.loss, 10)
            stream.packets += 100
            tools.updateStats(report, now + 3000)
            tryCompare(meter, "strength", 4)
            stub.update("peer-rtt", '["guest",460]')
            compare(meter.level, 1)
            compare(own.level, 4)
            report.send = {loss: 2}
            tools.updateStats(report, now + 3500)
            compare(own.level, 3)
            stub.update("media-reset", "")
            compare(meter.level, 0)
            compare(own.level, 0)
            tools.updateStats(report, now + 4000)
            compare(meter.level, 0)
            stream.packets += 30
            stream.jitter = 52
            tools.updateStats(report, now + 5000)
            compare(meter.level, 2)
            room.tiles.setProperty(1, "networkTime", now - 17000)
            compare(meter.level, 0)
            room.videoTile("guest/v1", "Ева", true)
            const screen = findChild(view, "tile-guest/v1")
            verify(!!screen && !screen.network.visible)
            room.participant({key: "another", name: "Иван", mic: true, camera: false})
            stream.key = "another"
            stream.packets += 100
            tools.updateStats(report, now + 6000)
            tryVerify(() => !!findChild(view, "tile-another"))
            compare(findChild(view, "tile-another").network.level, 0)
            const polls = stub.polls
            tools.click()
            wait(120)
            compare(stub.polls, polls + 1)
            stub.update("end", "")
            compare(Object.keys(tools.samples).length, 0)
        }

        function test_shareHintOnlyDuringSetup() {
            const view = createTemporaryObject(meeting, root)
            const hint = findChild(view, "shareHint")
            verify(!hint.visible)
            stub.update("share", "pending")
            tryCompare(hint, "opacity", 1)
            stub.update("share", "ready")
            verify(hint.message.length > 0)
            stub.update("share", "on")
            compare(hint.message, "")
            tryCompare(hint, "visible", false)
        }

        function test_confirmScreenShare() {
            if (Qt.platform.pluginName !== "offscreen")
                skip("Keep native dialogs off the desktop")
            const view = createTemporaryObject(meeting, root)
            const confirm = findChild(view, "confirmShare")
            verify(!!confirm)
            confirm.open()
            tryCompare(stub, "preparingShare", true)
            compare(room.sharing, "off")
            confirm.reject()
            tryCompare(stub, "preparingShare", false)
            compare(room.sharing, "off")
            confirm.open()
            tryCompare(stub, "preparingShare", true)
            confirm.accepted()
            tryCompare(room, "sharing", "pending")
            confirm.close()
        }

        function test_onlyPresenterCanPauseOrResume() {
            const view = createTemporaryObject(meeting, root)
            verify(!!view, "Meeting exists")
            const pause = findChild(view, "pauseScreen")
            verify(!!pause, "Pause button exists")
            const share = findChild(view, "shareScreen")
            verify(!!share, "Share button exists")
            const hint = findChild(view, "shareHint")
            verify(!!hint, "Sharing hint exists")
            room.videoTile("guest/v1", "Ева", true)
            compare(pause.visible, false)
            stub.update("share", "pending")
            compare(pause.visible, false)
            stub.update("share", "ready")
            compare(pause.visible, false)
            stub.update("share", "on")
            tryCompare(pause, "visible", true)
            tryCompare(hint, "visible", false)
            waitForRendering(view)
            const controlsY = pause.parent.y
            mouseClick(pause)
            tryCompare(room, "sharing", "paused")
            tryCompare(pause, "iconName", "play")
            compare(hint.message, "")
            verify(pause.text.includes("Продолжить показ экрана"))
            verify(pause.text.includes("участники видят последний кадр"))
            waitForRendering(view)
            compare(pause.parent.y, controlsY)
            tryVerify(() => room.find("desktop") >= 0)
            stub.update("reconnecting", '[1,"xmpp-transport"]')
            verify(hint.message.includes("Восстанавливаем связь"))
            stub.update("media-reset", "")
            stub.update("rejoined", '["guest"]')
            tryCompare(room, "sharing", "paused")
            compare(hint.message, "")
            mouseClick(pause)
            tryCompare(room, "sharing", "on")
            tryCompare(pause, "iconName", "pause")
            compare(pause.text, "Приостановить показ экрана")
            tryCompare(hint, "message", "")
            mouseClick(pause)
            tryCompare(room, "sharing", "paused")
            mouseClick(share)
            tryCompare(room, "sharing", "off")
            tryCompare(pause, "visible", false)
            tryVerify(() => room.find("desktop") < 0 && room.find("guest/v1") >= 0)
        }

        function test_popOutScreen() {
            const view = createTemporaryObject(meeting, root)
            room.videoTile("guest/v1", "Ева", true)
            room.tiles.setProperty(2, "frame", Qt.resolvedUrl("../qml/icons/camera.svg").toString())
            const tile = findChild(view, "tile-guest/v1")
            tryVerify(() => !!tile && tile.live)
            const button = findChild(tile, "popOut")
            verify(!!button)
            tryCompare(button, "enabled", true)
            mouseClick(button)
            tryCompare(view, "pipKey", "guest/v1")
            const pip = findChild(view, "screenPipWindow")
            verify(!!pip)
            tryCompare(pip, "visible", true)
            pip.close()
            tryCompare(view, "pipKey", "")
            mouseClick(button)
            tryCompare(pip, "visible", true)
            compare(view.pinned, "")
            room.remove("guest")
            tryCompare(view, "pipKey", "")
            tryCompare(pip, "visible", false)
        }

        function test_qualityDuringCall() {
            const view = createTemporaryObject(meeting, root)
            const button = findChild(view, "quality")
            verify(!!button)
            waitForRendering(view)
            mouseClick(button)
            const low = findChild(root.Window.window.contentItem, "quality360")
            verify(!!low)
            tryCompare(low, "visible", true)
            low.click()
            compare(stub.heightLimit, 360)
            compare(room.screenHeight, 360)
            tryCompare(low, "visible", false)
            mouseClick(button)
            const medium = findChild(root.Window.window.contentItem, "quality900")
            verify(!!medium)
            tryCompare(medium, "visible", true)
            medium.click()
            compare(room.screenHeight, 900)
            stub.update("end", "")
            stub.heightLimit = 0
            room.join("https://meet.example/demo", "Аня", "")
            compare(stub.heightLimit, 900)
            room.setQuality(0)
            compare(stub.heightLimit, 0)
        }

        function test_roomNameOnlyWhilePressed() {
            const view = createTemporaryObject(meeting, root)
            const title = findChild(view, "roomTitle")
            const reveal = findChild(view, "revealRoom")
            root.Window.window.requestActivate()
            tryCompare(root.Window.window, "active", true)
            waitForRendering(view)
            verify(!!title && !!reveal)
            verify(!title.text.includes(room.room))
            mousePress(reveal)
            compare(title.text, room.room)
            mouseRelease(reveal)
            verify(!title.text.includes(room.room))
            view.chatDetached = true
            const window = findChild(view, "chatWindow")
            tryCompare(window, "visible", true)
            verify(!window.title.includes(room.room))
        }

        function test_meetingDuration() {
            const view = createTemporaryObject(meeting, root)
            const time = findChild(view, "meetingDuration")
            verify(!!time && time.visible)
            tryVerify(() => time.now > 0)
            verify(time.text.includes("с входа"))
            const start = time.now - 3723000
            stub.update("meeting-start", String(start))
            compare(time.text, "1:02:03")
            stub.update("status", "Настройка WebRTC...")
            tryVerify(() => time.text !== "1:02:03", 2200)
            compare(room.meetingStartedAt, start)
            stub.update("end", "")
            verify(!time.visible)
            room.join("https://meet.example/demo", "Аня", "")
            verify(time.text.includes("с входа"))
            stub.update("meeting-start", "NaN")
            stub.update("meeting-start", String(Date.now() + 60000))
            verify(!room.diagnosticText().includes("serverAgeS="))
            verify(time.text.includes("с входа"))
            stub.update("meeting-start", String(time.now - 90061000))
            compare(time.text, "25:01:01")
        }

        function test_messageSound() {
            const view = createTemporaryObject(meeting, root)
            function receive(id, mine, history) {
                stub.update("message", JSON.stringify({messageId: id, mine, history, text: "123", name: "Ева"}))
            }
            receive("a", true, false)
            receive("b", false, true)
            compare(view.unread, 0)
            compare(stub.chimes, 0)
            receive("c", false, false)
            compare(view.unread, 1)
            compare(stub.chimes, 1)
            view.chatOpen = true
            receive("d", false, false)
            compare(view.unread, 0)
            compare(stub.chimes, 2)
            view.chatDetached = true
            const window = findChild(view, "chatWindow")
            tryCompare(window, "active", true)
            receive("e", false, false)
            compare(view.unread, 0)
            compare(stub.chimes, 3)
            window.showMinimized()
            tryCompare(window, "visibility", Window.Minimized)
            receive("f", false, false)
            compare(stub.chimes, 4)
            compare(view.unread, 1)
            receive("g", false, false)
            compare(stub.chimes, 5)
            compare(view.unread, 2)
        }

        function test_reconnectKeepsMeeting() {
            const view = createTemporaryObject(meeting, root)
            const entered = room.joinedAt
            const msg = {messageId: "before", actor: "guest", text: "Уже было", name: "Ева"}
            stub.update("message", JSON.stringify(msg))
            room.videoTile("peer:away/v1", "Тим", true)
            room.participant({key: "peer:away", name: "Тим"})
            room.rename("peer:away", "Тимофей")
            room.participant({key: "peer:bob", name: "Боб"})
            room.tiles.setProperty(room.find("peer:bob"), "gain", 42)
            stub.update("moderator", "true")
            view.chatOpen = true
            tryCompare(view, "chatProgress", 1)
            const edit = findChild(view, "chatInput")
            edit.text = "Черновик"
            stub.update("reconnecting", '[1,"xmpp-transport"]')
            edit.accepted()
            compare(edit.text, "Черновик")
            verify(room.joined && !room.moderator)
            stub.update("rejoined", JSON.stringify(["peer:bob", "guest"]))
            msg.history = true
            stub.update("message", JSON.stringify(msg))
            compare(room.messages.count, 1)
            compare(room.joinedAt, entered)
            compare(room.find("peer:away"), -1)
            compare(room.find("peer:away/v1"), -1)
            compare(room.displayName("peer:away", "Гость"), "Гость")
            verify(!room.reconnecting)
            compare(room.tiles.get(room.find("peer:bob")).gain, 42)
            edit.accepted()
            compare(stub.sent, "Черновик")
        }

        function test_chatWindow() {
            const view = createTemporaryObject(meeting, root)
            const toggle = findChild(view, "toggleChat")
            verify(!!toggle)
            toggle.click()
            tryCompare(view, "chatProgress", 1)
            const edit = findChild(view, "chatInput")
            edit.text = "Черновик"
            findChild(view, "moveChat").click()
            const window = findChild(view, "chatWindow")
            tryCompare(window, "visible", true)
            tryCompare(view, "chatProgress", 0)
            compare(edit.Window.window, window)
            compare(edit.text, "Черновик")
            window.showMinimized()
            tryCompare(window, "visibility", Window.Minimized)
            toggle.click()
            tryCompare(window, "visibility", Window.Windowed)
            verify(!view.chatOpen)
            findChild(view, "people").click()
            tryCompare(view, "chatProgress", 1)
            verify(view.peopleOpen && window.visible)
            stub.update("message", JSON.stringify({messageId: "m1", mine: false, text: "Привет", name: "Ева"}))
            tryVerify(() => !!findChild(window.contentItem, "react-m1"))
            findChild(window.contentItem, "react-m1").click()
            const picker = findChild(view, "reactionPicker")
            verify(!!picker)
            tryCompare(picker, "opened", true, 600)
            compare(picker.parent.Window.window, window)
            const choice = findChild(picker.contentItem, "choose-😁")
            verify(!!choice)
            compare(choice.Window.window, window)
            mouseClick(choice)
            compare(stub.reaction, "m1😁")
            edit.accepted()
            compare(stub.sent, "Черновик")
            compare(edit.text, "")
            edit.text = "Назад"
            findChild(window.contentItem, "moveChat").click()
            tryCompare(window, "visible", false)
            verify(view.chatOpen && !view.peopleOpen)
            compare(edit.Window.window, root.Window.window)
            compare(edit.text, "Назад")
            compare(view.unread, 0)
            findChild(view, "moveChat").click()
            tryCompare(view, "chatProgress", 0)
            window.close()
            tryCompare(window, "visible", false)
            verify(room.joined)
            toggle.click()
            tryCompare(view, "chatProgress", 1)
            compare(findChild(view, "chatInput").text, "Назад")
            findChild(view, "moveChat").click()
            tryCompare(window, "visible", true)
            stub.update("end", "")
            tryCompare(window, "visible", false)
            compare(view.chatDraft, "")
            verify(!view.chatDetached)
        }

        function test_switchPanels() {
            const view = createTemporaryObject(meeting, root)
            view.chatOpen = true
            tryCompare(view, "chatProgress", 1)
            const field = findChild(view, "chatInput")
            field.text = "Черновик"
            field.forceActiveFocus()
            view.peopleOpen = true
            tryVerify(() => view.peopleProgress > 0)
            // Without motion the loader detaches the field before deletion
            verify(!field || !field.Window.window || !field.enabled)
            view.chatOpen = true
            tryCompare(view, "peopleProgress", 0)
            compare(findChild(view, "chatInput").text, "Черновик")
            view.peopleOpen = true
            tryCompare(view, "peopleProgress", 1)
            tryVerify(() => !findChild(view, "chatInput"))
            view.chatOpen = true
            tryCompare(view, "peopleProgress", 0)
            const edit = findChild(view, "chatInput")
            verify(edit.enabled)
            edit.forceActiveFocus()
            tryCompare(edit, "activeFocus", true)
            compare(edit.text, "Черновик")
        }

        function test_reverseChat() {
            const view = createTemporaryObject(meeting, root)
            verify(!!view, "Component exists")
            view.chatOpen = true
            tryVerify(() => view.chatProgress > 0)
            view.chatOpen = false
            stub.update("message", JSON.stringify({mine: false, text: "123!", name: "Ева"}))
            compare(view.unread, 1)
            view.chatOpen = true
            tryCompare(view, "chatProgress", 1)
            compare(view.unread, 0)
            view.chatOpen = false
            tryCompare(view, "chatProgress", 0)
        }

        function checkRows(view, rows) {
            const grid = findChild(view, "tile-local").parent.GridView.view
            const w = grid.width / rows[0]
            const h = grid.height / rows.length
            let index = 0
            for (let r = 0; r < rows.length; ++r) {
                const left = (grid.width - w * rows[r]) / 2
                for (let c = 0; c < rows[r]; ++c) {
                    const tile = findChild(view, "tile-" + room.tiles.get(index++).key)
                    verify(!!tile)
                    tryVerify(() => {
                        const p = tile.mapToItem(grid, 0, 0)
                        return tile.visible && Math.abs(p.x - left - c * w) <= 1 && Math.abs(p.y - r * h) <= 1
                            && tile.width === Math.round(w) - grid.gap
                            && tile.height === Math.round(h) - grid.gap
                    }, 1000, tile.objectName)
                }
            }
            compare(index, room.tiles.count)
        }

        function test_tileRows_data() {
            return [
                {tag: "three", rows: [3]},
                {tag: "four", rows: [2, 2]},
                {tag: "five", rows: [3, 2]},
                {tag: "six", rows: [3, 3]},
                {tag: "eight", rows: [4, 4]},
                {tag: "nine", rows: [3, 3, 3]}
            ]
        }

        function test_tileRows(data) {
            const count = data.rows.reduce((a, b) => a + b, 0)
            for (let i = 2; i < count; ++i)
                room.participant({key: "peer:" + i, name: "Гость " + i})
            const view = createTemporaryObject(meeting, root)
            waitForRendering(view)
            checkRows(view, data.rows)
        }

        function test_gridWithScreenAndChat() {
            room.participant({key: "peer:a", name: "Анна"})
            room.participant({key: "peer:b", name: "Боб"})
            room.videoTile("peer:b/v1", "Боб", true)
            const view = createTemporaryObject(meeting, root)
            waitForRendering(view)
            checkRows(view, [3, 2])
            const screen = findChild(view, "tile-peer:b/v1")
            mouseClick(screen, screen.width - 30, screen.height / 2)
            compare(view.pinned, "peer:b/v1")
            view.chatOpen = true
            tryCompare(view, "chatProgress", 1)
            mouseClick(screen)
            compare(view.pinned, "")
            checkRows(view, [2, 2, 1])
            room.remove("peer:b/v1")
            view.chatOpen = false
            tryCompare(view, "chatProgress", 0)
            checkRows(view, [2, 2])
        }

        function test_retargetTileMotion() {
            const view = createTemporaryObject(meeting, root)
            waitForRendering(view)
            const guest = findChild(view, "tile-guest")
            const grid = guest.parent.GridView.view
            const start = guest.mapToItem(grid, 0, 0).x
            compare(start, Math.round(grid.width / 2))
            room.participant({key: "peer:a", name: "Максим"})
            const added = findChild(view, "tile-peer:a")
            if (!UI.Theme.reducedMotion) {
                verify(!added.enabled)
                tryVerify(() => guest.mapToItem(grid, 0, 0).x < start)
                const mid = guest.mapToItem(grid, 0, 0).x
                verify(mid > Math.round(grid.width / 3))
                verify(added.mapToItem(grid, 0, 0).y > 0)
                room.remove("peer:a")
                compare(guest.mapToItem(grid, 0, 0).x, mid)
            } else {
                checkRows(view, [3])
                room.remove("peer:a")
            }
            checkRows(view, [2])
        }

        function test_previewButtons() {
            failOnWarning(/Binding loop detected/)
            const win = createTemporaryObject(preview, root)
            win.width = win.minimumWidth
            win.height = win.minimumHeight
            const page = win.contentItem
            waitForRendering(page)
            const local = findChild(page, "tile-local")
            const grid = local.parent.GridView.view
            const call = createTemporaryObject(meeting, root, {width: win.width, height: win.height})
            waitForRendering(call)
            const original = findChild(call, "tile-local").parent.GridView.view
            compare(grid.width, original.width)
            compare(grid.height, original.height)
            const more = findChild(page, "addTile")
            const less = findChild(page, "removeTile")
            const title = findChild(page, "meetingTitle")
            const timer = findChild(page, "meetingDuration")
            verify(!!title)
            verify(Math.abs(less.mapToItem(title, 0, less.height / 2).y - title.height / 2) <= 1)
            verify(less.mapToItem(title, 0, 0).x >= title.implicitWidth)
            verify(more.mapToItem(timer, more.width, 0).x <= 0)
            compare(grid.count, 5)
            compare(grid.columns, 3)
            const last = findChild(page, "tile-peer:4")
            tryCompare(last, "enabled", true)
            less.click()
            if (!UI.Theme.reducedMotion) {
                tryVerify(() => last.parent && last.parent.opacity < 1)
                verify(!last.enabled && last.parent.opacity > 0)
                verify(last.mapToItem(grid, 0, 0).y > grid.height / 2)
            }
            tryVerify(() => !findChild(page, "tile-peer:4"))
            for (let i = 0; i < 3; ++i)
                less.click()
            compare(grid.count, 1)
            verify(!less.enabled)
            for (let i = 0; i < 19; ++i)
                more.click()
            tryCompare(grid, "count", 20)
            local.session.backend.share(true)
            tryCompare(grid, "count", 21)
            less.click()
            tryCompare(grid, "count", 20)
        }

        function test_compactTile() {
            const view = createTemporaryObject(meeting, root, {width: 760, height: 540, chatOpen: true})
            for (let i = 2; i < 36; ++i)
                room.participant({key: "peer:" + i, name: "Гость " + i})
            const guest = findChild(view, "tile-guest")
            const caption = findChild(guest, "tileCaption")
            tryVerify(() => !caption.visible && guest.width > 0)
            verify(guest.Accessible.name.includes("Ева"))
            guest.click()
            tryVerify(() => caption.visible && guest.width > 300)
            guest.click()
            tryCompare(caption, "visible", false)
        }

        function test_pinAndRemove() {
            const view = createTemporaryObject(meeting, root)
            verify(!!view, "Component exists")
            waitForRendering(view)
            mouseClick(view, 650, 200)
            tryCompare(view, "pinned", "guest")
            room.remove("guest")
            tryCompare(view, "pinned", "")
            stub.update("share", "on")
            tryCompare(room.tiles, "count", 2)
            stub.update("share", "off")
            tryCompare(room.tiles, "count", 1)
        }

        function test_unpinAfterChatResize() {
            const view = createTemporaryObject(meeting, root)
            verify(!!view, "Component exists")
            waitForRendering(view)
            mouseClick(view, 650, 200)
            tryCompare(view, "pinned", "guest")
            view.chatOpen = true
            tryCompare(view, "chatProgress", 1)
            mouseClick(view, 120, 200)
            tryCompare(view, "pinned", "")
        }
    }
}
