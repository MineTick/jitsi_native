import QtQuick
import QtQuick.Dialogs as Dialogs
import QtCore
import "components"

Item {
    id: root
    required property var backend
    property bool mic: false
    property bool camera: false
    property bool busy: false
    property bool joined: false
    property int reconnectAttempt: 0
    readonly property bool reconnecting: reconnectAttempt > 0
    property bool quitting: false
    property string sharing: "off"
    property int screenHeight
    property string status
    property string room
    property double joinedAt: 0
    property double joinStartedAt: 0
    property double meetingStartedAt: 0
    property bool filesReady: false
    property bool fileBusy: false
    property string previewId
    property string previewImage
    property string imageDraft
    property var chatReply: null
    property string nickname
    property string invitation
    property bool moderator: false
    property bool hand: false
    property var aliases: ({})
    property var codec: ({})
    property var diagnostics: []
    property string xmppTransport
    property string meetingCode
    property string expectedMeeting
    readonly property int soloCount: {
        let count = 0
        for (let i = 0; i < tiles.count; ++i)
            if (tiles.get(i).solo)
                ++count
        return count
    }
    readonly property RoomBook book: RoomBook { backend: root.backend }
    readonly property bool inhibitDisplay: joined && book.keepScreenOn
    readonly property int people: {
        let n = 0
        for (let i = 0; i < tiles.count; ++i)
            if (tiles.get(i).member)
                ++n
        return n
    }
    onPeopleChanged: {
        if (joined)
            recordDiagnostic(Date.now(), "participants=" + people)
    }
    property int serial
    readonly property ListModel tiles: ListModel {}
    readonly property ListModel messages: ListModel {
        id: chatMessages
        signal myReaction(int index, string emoji)
    }
    signal cameraError(string message)
    signal warning(string message)
    signal notice(string message)
    signal incomingMessage()
    signal mark(string key, string sender, real px, real py, bool pin)
    signal statistics(var report)
    signal mediaReset()

    function recordDiagnostic(now, line) {
        if (joinStartedAt)
            diagnostics = diagnostics.slice(-119).concat((Math.max(0, now - joinStartedAt) / 1000).toFixed(1) + "s " + line)
    }

    function diagnosticText() {
        let header = "Jitsi Native " + Qt.application.version + " " + Qt.platform.os
        if (xmppTransport)
            header += " xmpp=" + xmppTransport
        if (meetingCode)
            header += " meeting=" + meetingCode
        return header + "\n" + diagnostics.join("\n")
    }

    function copyDiagnostics() {
        backend.copy_diagnostics(diagnosticText())
        notice(qsTr("Лог связи скопирован"))
    }

    function saveDiagnostics() {
        logFile.snapshot = diagnosticText()
        logFile.selectedFile = StandardPaths.writableLocation(StandardPaths.DownloadLocation)
            + "/Jitsi-" + Qt.formatDateTime(new Date(), "yyyyMMdd-hhmmss") + ".txt"
        logFile.open()
    }

    Dialogs.FileDialog {
        id: logFile
        objectName: "diagnosticsFile"
        property string snapshot
        parentWindow: root.Window.window
        title: qsTr("Сохранить лог связи")
        fileMode: Dialogs.FileDialog.SaveFile
        defaultSuffix: "txt"
        onAccepted: {
            if (root.backend.save_diagnostics(selectedFile.toString(), snapshot))
                root.notice(qsTr("Лог связи сохранён"))
            else
                root.warning(qsTr("Не удалось сохранить лог связи"))
            snapshot = ""
        }
        onRejected: snapshot = ""
    }

    function displayName(key, fallback) {
        return (key && aliases[key.split("/")[0]]) || fallback || ""
    }

    function rename(key, value) {
        const names = Object.assign({}, aliases)
        const alias = value.trim().slice(0, 60)
        if (alias)
            names[key] = alias
        else
            delete names[key]
        aliases = names
    }

    function mix(key, gain, solo) {
        const i = find(key)
        if (i <= 0 || !tiles.get(i).member)
            return
        gain = Math.max(0, Math.min(200, Math.round(gain)))
        tiles.set(i, {gain, solo})
        backend.mix(key, gain, solo)
    }

    function receiveVideo(key, limit, priority) {
        const i = find(key)
        if (i < 0 || !key.startsWith("peer:"))
            return
        if (limit === 0) {
            priority = false
            tiles.setProperty(i, "frame", "")
        }
        tiles.set(i, {limit, priority})
        backend.receive_video(key, limit, priority)
    }

    Timer {
        id: silence
        interval: 100
        repeat: true
        onTriggered: {
            let active = false
            const now = Date.now()
            for (let i = 0; i < root.tiles.count; ++i) {
                const person = root.tiles.get(i)
                if (!person.level)
                    continue
                if (now - person.lastVoice >= 340)
                    root.tiles.setProperty(i, "level", 0)
                else
                    active = true
            }
            if (!active)
                stop()
        }
    }

    function fileIndex(id) {
        for (let i = messages.count - 1; i >= 0; --i)
            if (messages.get(i).fileId === id)
                return i
        return -1
    }

    function stanzaIndex(id) {
        if (id) {
            for (let i = messages.count - 1; i >= 0; --i) {
                if (messages.get(i).stanzaId === id)
                    return i
            }
        }
        return -1
    }

    function quoteText(name, text) {
        const quote = (name + " · " + text).replace(/\s+/g, " ").trim()
        let end = 0
        for (let i = 0; i < 240 && end < quote.length; ++i) {
            end += quote.codePointAt(end) > 0xffff ? 2 : 1
        }
        return end < quote.length ? quote.slice(0, end) + "..." : quote
    }

    function replayed(message) {
        if (!message.history || !message.messageId)
            return false
        for (let i = messages.count - 1; i >= 0; --i) {
            const old = messages.get(i)
            if (old.messageId === message.messageId && old.actor === message.actor)
                return true
        }
        return false
    }

    function reaction(data) {
        if (!data.messageId)
            return
        for (let i = messages.count - 1; i >= 0; --i) {
            const message = messages.get(i)
            if (message.messageId !== data.messageId)
                continue
            const list = message.reactions
            const person = {actor: data.actor, name: data.name}
            const pending = new Set(data.emojis ?? [data.emoji])
            for (let j = list.count - 1; j >= 0; --j) {
                const item = list.get(j)
                const active = pending.delete(item.emoji)
                if (!active && !data.emojis)
                    continue
                const voters = item.voters
                let k = 0
                while (k < voters.count && voters.get(k).actor !== person.actor)
                    ++k
                if (active && k === voters.count) {
                    voters.append(person)
                    if (data.mine)
                        chatMessages.myReaction(i, item.emoji)
                } else if (!active && k < voters.count)
                    voters.remove(k)
                if (!voters.count)
                    list.remove(j)
                else if (data.mine)
                    list.setProperty(j, "mine", active)
            }
            for (const emoji of pending)
                if (list.count < 64) {
                    list.append({emoji, mine: data.mine, voters: [person]})
                    if (data.mine)
                        chatMessages.myReaction(i, emoji)
                }
            return
        }
    }

    function voice(key, level) {
        const index = find(key)
        if (index < 0)
            return
        const person = tiles.get(index)
        if (!person.member || !person.mic)
            return
        tiles.set(index, {level, lastVoice: Date.now()})
        if (!silence.running)
            silence.start()
    }

    function updateLocalTile() {
        tiles.set(0, { mic, camera })
        if (!mic)
            tiles.setProperty(0, "level", 0)
        if (!camera)
            tiles.setProperty(0, "frame", "")
    }

    function setQuality(height: int) {
        screenHeight = height
        book.settings.setValue("screenHeight", height)
        book.settings.sync()
        backend.quality(height)
    }

    function devices(audio, video) {
        mic = audio
        camera = video
        if (joined) {
            updateLocalTile()
            backend.devices(mic, camera)
        }
    }

    function join(link, name, password, credentials) {
        diagnostics = []
        xmppTransport = ""
        meetingCode = ""
        const match = /#jn-meeting=([a-f0-9]{10})(?:#|$)/i.exec(link.trim())
        expectedMeeting = match ? match[1].toLowerCase() : ""
        joinStartedAt = Date.now()
        busy = true
        status = qsTr("Загрузка настроек...")
        recordDiagnostic(joinStartedAt, "status=" + status)
        nickname = name.trim() || qsTr("Гость")
        invitation = book.clean(link)
        tiles.append({key: "local", name: nickname, mic, camera, frame: "", screen: false,
                      rtt: 0, rttTime: 0, loss: -1, jitter: -1, networkTime: 0,
                      moderator: false, hand: false, member: true, level: 0, lastVoice: 0,
                      gain: 100, solo: false, limit: -1, priority: false})
        backend.join(link.trim(), nickname, password, credentials || [], mic, camera)
    }

    function find(key) {
        for (let i = 0; i < tiles.count; ++i)
            if (tiles.get(i).key === key)
                return i
        return -1
    }

    function remove(key) {
        if (aliases[key])
            rename(key, "")
        for (let i = tiles.count - 1; i > 0; --i) {
            const id = tiles.get(i).key
            if (id === key || id.startsWith(key + "/"))
                tiles.remove(i)
        }
    }

    function participant(person) {
        const index = find(person.key)
        person.member = true
        person.moderator = !!person.moderator
        person.hand = !!person.hand
        if (index < 0 || !person.mic)
            person.level = 0
        if (index >= 0) {
            tiles.set(index, person)
            if (!person.camera)
                tiles.setProperty(index, "frame", "")
        } else {
            person.frame = ""
            person.screen = false
            person.gain = 100
            person.solo = false
            person.limit = -1
            person.priority = false
            tiles.append(person)
        }
    }

    function videoTile(key, name, screen) {
        tiles.append({key, name, mic: false, camera: true, frame: "", screen,
                      member: false, moderator: false, hand: false, level: 0,
                      gain: 100, solo: false, limit: -1, priority: false})
    }

    function screens(sources) {
        for (let i = tiles.count - 1; i > 0; --i) {
            const tile = tiles.get(i)
            if (tile.screen && tile.key !== "desktop" && !sources.some(pair => pair[0] === tile.key))
                tiles.remove(i)
        }
        for (const [key, name] of sources) {
            const index = find(key)
            if (index >= 0)
                tiles.set(index, {name, screen: true})
            else
                videoTile(key, name, true)
        }
    }

    function frame(key, ssrc) {
        let index = find(key)
        if (index < 0) {
            const owner = find(key.split("/")[0])
            const label = owner < 0 ? qsTr("Видео") : tiles.get(owner).name
            videoTile(key, label, key.includes("/"))
            index = tiles.count - 1
        }
        if (tiles.get(index).limit !== 0)
            tiles.setProperty(index, "frame", "image://video/" + ssrc + "/" + (++serial))
    }

    Connections {
        target: root.backend
        function onUpdate(kind, data) {
            switch (kind) {
            case "status":
                root.status = data
                root.recordDiagnostic(Date.now(), "status=" + data)
                break
            case "warning": root.warning(data); break
            case "diagnostic": root.recordDiagnostic(Date.now(), data); break
            case "output-error":
                root.recordDiagnostic(Date.now(), "audio output-error")
                root.warning(qsTr("Вывод звука: %1").arg(data))
                break
            case "input-error":
                root.recordDiagnostic(Date.now(), "audio input-error")
                root.warning(qsTr("Микрофон: %1").arg(data))
                break
            case "snapshot": root.notice(qsTr("Кадр сохранён · %1").arg(data)); break
            case "codec": root.codec = JSON.parse(data); break
            case "stats": root.statistics(JSON.parse(data)); break
            case "peer-rtt": {
                const [key, rtt] = JSON.parse(data)
                const i = root.find(key)
                if (i > 0)
                    root.tiles.set(i, {rtt, rttTime: Date.now()})
                break
            }
            case "mark": {
                const [key, sender, px, py, pin] = JSON.parse(data)
                root.mark(key, sender, px, py, pin)
                break
            }
            case "camera-error": root.cameraError(data); break
            case "moderator":
                root.moderator = data === "true"
                if (root.tiles.count)
                    root.tiles.setProperty(0, "moderator", root.moderator)
                break
            case "hand":
                root.hand = data === "true"
                if (root.tiles.count)
                    root.tiles.setProperty(0, "hand", root.hand)
                break
            case "reconnecting": {
                const [attempt, cause] = JSON.parse(data)
                root.imageDraft = ""
                root.chatReply = null
                root.reconnectAttempt = attempt
                root.moderator = false
                root.tiles.setProperty(0, "moderator", false)
                root.filesReady = false
                root.fileBusy = false
                root.status = qsTr("Нет связи")
                data = "reconnect cause=" + cause + " attempt=" + attempt + " xmpp=" + (root.xmppTransport || "-")
            }
            // fallthrough
            case "media-reset":
                root.recordDiagnostic(Date.now(), "reset " + data)
                root.codec = ({})
                root.mediaReset()
                for (let i = 0; i < root.tiles.count; ++i)
                    root.tiles.set(i, {frame: "", level: 0, rttTime: 0, networkTime: 0})
                break
            case "rejoined": {
                if (!root.expectedMeeting)
                    root.expectedMeeting = root.meetingCode
                root.meetingCode = ""
                root.meetingStartedAt = 0
                const current = new Set(JSON.parse(data))
                for (let i = root.tiles.count - 1; i > 0; --i) {
                    const key = root.tiles.get(i).key
                    if (key !== "desktop" && !current.has(key.split("/")[0])) {
                        if (root.aliases[key])
                            root.rename(key, "")
                        root.tiles.remove(i)
                    }
                }
                root.reconnectAttempt = 0
                break
            }
            case "joined":
                root.room = data
                root.joinedAt = Date.now()
                if (!root.joinStartedAt)
                    root.joinStartedAt = root.joinedAt
                const height = Number(root.book.settings.value("screenHeight", 0))
                root.screenHeight = [360, 720, 900, 1080].includes(height) ? height : 0
                if (root.screenHeight && root.backend.quality)
                    root.backend.quality(root.screenHeight)
                root.joined = true
                root.recordDiagnostic(root.joinedAt, "joined participants=" + root.people
                    + " joinMs=" + Math.max(0, root.joinedAt - root.joinStartedAt))
                break
            case "xmpp":
                root.xmppTransport = data
                break
            case "meeting-code":
                if (root.expectedMeeting && root.expectedMeeting !== data && root.meetingCode !== data) {
                    root.recordDiagnostic(Date.now(), "meeting-mismatch expected=" + root.expectedMeeting + " actual=" + data)
                    root.warning(qsTr("По этой ссылке открылась другая встреча. Ожидали %1, получили %2.")
                        .arg(root.expectedMeeting).arg(data))
                }
                root.meetingCode = data
                break
            case "meeting-start": {
                const start = Number(data)
                const now = Date.now()
                if (root.joined && start > 0 && start <= now) {
                    root.meetingStartedAt = start
                    root.recordDiagnostic(now, "serverAgeS=" + Math.floor((now - start) / 1000))
                }
                break
            }
            case "devices": {
                const devices = JSON.parse(data)
                root.mic = devices[0]
                root.camera = devices[1]
                root.updateLocalTile()
                break
            }
            case "share":
                if (data === "on" || data === "paused" || data === "off")
                    root.recordDiagnostic(Date.now(), "screen " + data)
                root.sharing = data
                if ((data === "on" || data === "paused") && root.find("desktop") < 0)
                    root.videoTile("desktop", root.nickname, true)
                if (data === "off")
                    root.remove("desktop")
                break
            case "participant": root.participant(JSON.parse(data)); break
            case "screens": root.screens(JSON.parse(data)); break
            case "voice": {
                const pair = JSON.parse(data)
                root.voice(pair[0], pair[1])
                break
            }
            case "remove": root.remove(data); break
            case "frame": {
                const pair = JSON.parse(data)
                root.frame(pair[0], pair[1])
                break
            }
            case "notice": root.notice(data); break
            case "files-ready": root.filesReady = true; break
            case "image-draft": root.imageDraft = "data:image/png;base64," + data; break
            case "file-busy": root.fileBusy = data === "true"; break
            case "file-removed": {
                const index = root.fileIndex(data)
                if (index >= 0)
                    root.messages.remove(index)
                if (data === root.previewId) {
                    root.previewId = ""
                    root.previewImage = ""
                }
                break
            }
            case "preview": {
                const [id, image] = JSON.parse(data)
                if (root.fileIndex(id) >= 0) {
                    root.previewId = id
                    root.previewImage = "data:image/png;base64," + image
                }
                break
            }
            case "message": {
                const message = JSON.parse(data)
                if ((message.fileId && root.fileIndex(message.fileId) >= 0) || root.replayed(message))
                    break
                if (root.messages.count >= 500)
                    root.messages.remove(0)
                message.messageId = message.messageId || ""
                message.stanzaId = message.stanzaId || ""
                message.replyTo = message.replyTo || ""
                message.quote = message.quote || ""
                if (message.replyTo && !message.quote) {
                    const target = root.stanzaIndex(message.replyTo)
                    if (target >= 0) {
                        const original = root.messages.get(target)
                        message.quote = root.quoteText(original.name, original.text)
                    } else
                        message.quote = qsTr("Исходного сообщения нет в истории")
                }
                message.fileId = message.fileId || ""
                message.fileSize = message.fileSize || 0
                message.formattedText = message.formattedText || ""
                message.reactions = []
                root.messages.append(message)
                if (root.joined && !message.mine && !message.history)
                    root.incomingMessage()
                break
            }
            case "reaction": root.reaction(JSON.parse(data)); break
            case "end":
                if (root.joined)
                    root.recordDiagnostic(Date.now(), data ? "disconnected" : "left")
                else
                    root.recordDiagnostic(Date.now(), data ? "join-failed" : "join-cancelled")
                root.joinStartedAt = 0
                silence.stop()
                root.mediaReset()
                root.moderator = false
                root.hand = false
                root.invitation = ""
                root.room = ""
                root.camera = false
                root.mic = false
                root.busy = false
                root.joined = false
                root.reconnectAttempt = 0
                root.joinedAt = 0
                root.meetingStartedAt = 0
                root.filesReady = false
                root.fileBusy = false
                root.previewId = ""
                root.previewImage = ""
                root.imageDraft = ""
                root.chatReply = null
                root.sharing = "off"
                root.status = ""
                root.tiles.clear()
                root.aliases = ({})
                root.codec = ({})
                root.messages.clear()
                if (data)
                    root.warning(data)
                if (root.quitting)
                    Qt.quit()
                break
            }
        }
    }
}
