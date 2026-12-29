import QtQuick
import QtMultimedia
import "components"

VideoOutput {
    id: root
    required property var session
    fillMode: VideoOutput.PreserveAspectCrop
    mirrored: true
    clip: true
    opacity: sourceRect.width > 0 ? 1 : 0
    Behavior on opacity { Tween { ms: 180 } }

    Component.onCompleted: Qt.callLater(startPreview)
    MediaDevices { id: devices }

    function startPreview() {
        if (!session.camera || session.busy)
            return
        if (!devices.videoInputs.length) {
            session.cameraError(qsTr("Камера не найдена"))
            session.camera = false
            return
        }
        camera.start()
    }

    CaptureSession {
        videoOutput: root
        camera: Camera {
            id: camera
            onErrorOccurred: (error, message) => {
                if (error === Camera.NoError)
                    return
                root.session.cameraError(message)
                root.session.camera = false
            }
        }
    }
}
