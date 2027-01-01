import QtQuick
import QtCore

QtObject {
    id: root
    required property var backend
    property url storage: StandardPaths.writableLocation(StandardPaths.GenericConfigLocation) + "/jitsi-native/rooms.ini"
    property alias keepScreenOn: store.keepScreenOn
    readonly property Settings settings: Settings {
        id: store
        property bool keepScreenOn: true
        property bool checkUpdates: true
        property bool downloadUpdates: false
        property bool installUpdatesOnExit: false
        location: root.storage
    }
    property var links: []
    property string lastName
    Component.onCompleted: {
        lastName = store.value("displayName", "")
        const saved = store.value("rooms", "")
        links = saved ? saved.split("\n").filter(link => clean(link) === link) : []
    }

    function clean(link: string): string {
        return link && backend.room_link ? backend.room_link(link, "") : ""
    }

    function displayName(link: string): string {
        const url = clean(link)
        return links.includes(url) ? roomNames()[url] ?? lastName : lastName
    }

    function roomNames() {
        try {
            const names = JSON.parse(store.value("roomNames", "{}"))
            if (names && typeof names === "object" && !Array.isArray(names))
                return names
        } catch (e) {}
        return {}
    }

    function setRoomName(url: string, name) {
        const names = roomNames()
        if (name === undefined)
            delete names[url]
        else
            names[url] = name
        store.setValue("roomNames", JSON.stringify(names))
    }

    function accountKey(url: string): string {
        return "xmpp/" + encodeURIComponent(url.split("/").slice(0, 3).join("/"))
    }

    function account(link: string): string {
        const url = clean(link)
        return url ? store.value(accountKey(url), "") : ""
    }

    function remember(link: string, name: string, username: string) {
        const url = clean(link)
        if (!url)
            return
        lastName = name.trim()
        store.setValue("displayName", lastName)
        if (links.includes(url))
            setRoomName(url, lastName)
        if (username)
            store.setValue(accountKey(url), username)
        store.sync()
    }

    function setSaved(link: string, saved: bool) {
        const url = clean(link)
        if (!url)
            return
        const next = links.filter(item => item !== url)
        if (saved)
            next.unshift(url)
        else
            setRoomName(url, undefined)
        store.setValue("rooms", next.join("\n"))
        store.sync()
        links = next
    }
}
