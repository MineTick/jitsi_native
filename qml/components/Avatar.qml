import QtQuick

Rectangle {
    id: root
    required property string name
    readonly property color accent: Qt.hsva(Math.max(0, color.hsvHue), Math.min(color.hsvSaturation, 0.72), 1, 1)
    implicitWidth: Math.min(108, parent.height * 0.3, parent.width * 0.3)
    implicitHeight: implicitWidth
    radius: width / 2
    readonly property string letters: {
        const base = name.split("@")[0]
        const clean = base.replace(/(\s*[(\[{][^)\]}]*[)\]}])+$/, "").trim() || base
        const words = clean.split(/[\s._;,|/\\'"()#&-]+/).filter(Boolean)
        const first = s => s ? String.fromCodePoint(s.codePointAt(0)).toUpperCase() : ""
        return first(words[0]) + (words.length > 1 ? first(words[words.length - 1]) : "")
    }
    color: {
        const palette = ["#6a50d3", "#ff9b42", "#df486f", "#73348c", "#b23683",
                         "#f96e57", "#4380e2", "#238561", "#00a8b3"]
        let sum = 0
        for (const letter of name)
            sum += letter.codePointAt(0)
        return palette[sum % palette.length]
    }
    Behavior on color { Tween { duration: Theme.durationPalette } }
    Text {
        id: initials
        anchors.centerIn: parent
        font.pixelSize: root.width * 0.38
        font.weight: Font.DemiBold
        color: "white"
        textFormat: Text.PlainText
        text: root.letters
        opacity: text ? 1 : 0
        scale: 0.85 + opacity * 0.15
        Behavior on opacity { Tween {} }
    }
    Glyph {
        name: "person"
        color: "white"
        size: root.width * 0.48
        anchors.centerIn: parent
        opacity: 1 - initials.opacity
        visible: opacity > 0
    }
}
