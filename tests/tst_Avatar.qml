import QtQuick
import QtTest
import "../qml/components"

TestCase {
    id: root
    name: "Avatar"
    when: windowShown
    Avatar { id: avatar; name: "Серпенс" }

    function test_colorUsesFullName() {
        compare(avatar.letters, "С")
        compare(String(avatar.color), "#6a50d3")
        avatar.name = "С"
        tryCompare(avatar, "color", Qt.color("#b23683"))
        avatar.name = "Alice M Smith (Team)"
        compare(avatar.letters, "AS")
    }
}
