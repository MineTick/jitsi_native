pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Shapes

Item {
    id: root
    required property int level
    required property color accent
    property real strength: level / 100
    readonly property color highlight: Qt.tint(accent, "#90ffffff")
    readonly property var hints: Qt.styleHints
    objectName: "speakerOutline"
    clip: true
    Behavior on strength { Tween { ms: 145 } }
    Accessible.ignored: true

    Repeater {
        model: 8
        Rectangle {
            required property int index
            anchors.fill: parent
            radius: 14
            color: "transparent"
            border.width: 4 + index * 2
            border.color: root.accent
            opacity: (0.065 + root.strength * 0.075) * Math.pow(0.7, index)
        }
    }

    Shape {
        anchors.fill: parent
        preferredRendererType: Shape.CurveRenderer
        ShapePath {
            strokeWidth: -1
            fillRule: ShapePath.OddEvenFill
            fillGradient: ConicalGradient {
                centerX: root.width / 2
                centerY: root.height / 2
                NumberAnimation on angle {
                    from: 0
                    to: 360
                    duration: 7200
                    loops: Animation.Infinite
                    running: root.visible && (root.hints.accessibility?.motionPreference ?? 0) !== Qt.ReducedMotion
                }
                GradientStop { position: 0; color: root.accent }
                GradientStop { position: 0.14; color: root.highlight }
                GradientStop { position: 0.24; color: root.accent }
                GradientStop { position: 0.44; color: Qt.hsva((root.accent.hsvHue + 0.96) % 1, 0.76, 1, 1) }
                GradientStop { position: 0.56; color: root.accent }
                GradientStop { position: 0.64; color: root.highlight }
                GradientStop { position: 0.73; color: root.accent }
                GradientStop { position: 0.9; color: Qt.hsva((root.accent.hsvHue + 0.04) % 1, 0.7, 1, 1) }
                GradientStop { position: 1; color: root.accent }
            }
            PathRectangle { width: root.width; height: root.height; radius: 14 }
            PathRectangle {
                x: 3
                y: 3
                width: Math.max(0, root.width - 6)
                height: Math.max(0, root.height - 6)
                radius: 11
            }
        }
    }
}
