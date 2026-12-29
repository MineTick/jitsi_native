use anyhow::{ensure, Result};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

pub struct Screen;

pub async fn open() -> Result<Option<Screen>> {
    // Both CoreGraphics calls are parameterless and available on Monterey
    ensure!(
        unsafe { CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() },
        "Разрешите запись экрана в настройках конфиденциальности macOS и перезапустите клиент"
    );
    Ok(Some(Screen))
}

impl Screen {
    pub fn target(&self) -> (i32, u32, u64) {
        // AVFoundation opens the main display without a PipeWire descriptor
        (-1, 0, 0)
    }

    pub async fn reopen(self) -> Result<Option<Self>> {
        open().await
    }

    pub async fn closed(&mut self) {
        // AVFoundation reports capture failures through the GStreamer bus
        std::future::pending::<()>().await;
    }

    pub async fn close(self) -> Option<()> {
        Some(())
    }
}
