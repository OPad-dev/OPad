//! The Hall Effect calibration panel on Keys: whether it is open, and where
//! the calibration it shows is (D4-31)

use crate::*;
use opad_model::HeCalibrationProgress;

#[derive(Debug, Default)]
pub struct Calibration {
    view: CalView,
    /// Raised by each start, cancel and pad change: an answer to an older
    /// request is dropped
    epoch: u64,
}

#[derive(Debug, Default)]
enum CalView {
    /// Keys shows its sections
    #[default]
    Closed,
    Open(CalPanel),
}

#[derive(Debug, Default)]
struct CalPanel {
    phase: CalPhase,
    /// A line under the steps: what is happening or what went wrong
    note: Option<String>,
}

#[derive(Debug, Default)]
enum CalPhase {
    /// Nothing asked of the pad
    #[default]
    Idle,
    /// Start was pressed: no progress from the pad yet
    Starting,
    /// What the pad last said
    Progress(HeCalibrationProgress),
}

impl Calibration {
    pub fn is_open(&self) -> bool {
        matches!(self.view, CalView::Open(_))
    }

    /// Show the panel, with a fresh note
    pub fn open(&mut self) {
        match &mut self.view {
            CalView::Open(panel) => panel.note = None,
            CalView::Closed => self.view = CalView::Open(CalPanel::default()),
        }
    }

    pub fn close(&mut self) {
        self.view = CalView::Closed;
    }

    /// A calibration is starting or under way: the panel stays open behind
    /// other pages
    pub fn is_running(&self) -> bool {
        match self.panel().map(|p| &p.phase) {
            Some(CalPhase::Starting) => true,
            Some(CalPhase::Progress(p)) => p.stage.is_running(),
            _ => false,
        }
    }

    pub fn progress(&self) -> Option<&HeCalibrationProgress> {
        match self.panel().map(|p| &p.phase) {
            Some(CalPhase::Progress(p)) => Some(p),
            _ => None,
        }
    }

    pub fn starting(&self) -> bool {
        matches!(self.panel().map(|p| &p.phase), Some(CalPhase::Starting))
    }

    pub fn note(&self) -> Option<&str> {
        self.panel().and_then(|p| p.note.as_deref())
    }

    /// The epoch an answer must carry to count
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Start was pressed: the epoch its answer carries
    pub fn start(&mut self) -> u64 {
        self.epoch = self.epoch.wrapping_add(1);
        let panel = self.panel_mut_or_open();
        panel.phase = CalPhase::Starting;
        panel.note = Some("Starting calibration on pad...".to_string());
        self.epoch
    }

    /// The pad's answer to Start: `true` once it took it. A refusal goes back
    /// to the first step; say why with [`Calibration::failed`].
    pub fn started(&mut self, epoch: u64, ok: bool) -> bool {
        if epoch != self.epoch {
            return false;
        }
        if let Some(panel) = self.panel_mut() {
            if ok {
                panel.note = None;
            } else if matches!(panel.phase, CalPhase::Starting) {
                panel.phase = CalPhase::Idle;
            }
        }
        true
    }

    /// Cancel was pressed: the epoch its answer carries
    pub fn cancel(&mut self) -> u64 {
        self.epoch = self.epoch.wrapping_add(1);
        if let Some(panel) = self.panel_mut() {
            if matches!(panel.phase, CalPhase::Starting) {
                panel.phase = CalPhase::Idle;
            }
            panel.note = Some("Cancelling calibration...".to_string());
        }
        self.epoch
    }

    /// The pad's answer to Cancel; `false` for a stale one. A refusal keeps
    /// the step on screen; say why with [`Calibration::failed`].
    pub fn cancelled(&mut self, epoch: u64, ok: bool) -> bool {
        if epoch != self.epoch {
            return false;
        }
        if let (true, Some(panel)) = (ok, self.panel_mut()) {
            panel.phase = CalPhase::Idle;
            panel.note = Some("Calibration cancelled.".to_string());
        }
        true
    }

    /// A request that did not work: `text` on the panel, unless the daemon
    /// was not there to answer (`raw`)
    pub fn failed(&mut self, text: &str, raw: &str) {
        if let Some(panel) = self.panel_mut() {
            panel.note = Some(
                if raw.starts_with("daemon unreachable") {
                    "OPad's service did not answer. Try again in a moment."
                } else {
                    text
                }
                .to_string(),
            );
        }
    }

    /// The pad's progress; dropped when it answers an older request
    pub fn progress_arrived(&mut self, epoch: u64, progress: Option<HeCalibrationProgress>) {
        if epoch != self.epoch {
            return;
        }
        if let Some(panel) = self.panel_mut() {
            match progress {
                Some(p) => panel.phase = CalPhase::Progress(p),
                None if matches!(panel.phase, CalPhase::Progress(_)) => {
                    panel.phase = CalPhase::Idle
                }
                None => {}
            }
        }
    }

    /// The pad went away or another one came: nothing in flight counts
    pub fn pad_changed(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        if let Some(panel) = self.panel_mut() {
            panel.phase = CalPhase::Idle;
        }
    }

    /// The panel asked for progress with no pad connected
    pub fn pad_missing(&mut self) {
        if let Some(panel) = self.panel_mut() {
            if matches!(panel.phase, CalPhase::Progress(_)) {
                panel.phase = CalPhase::Idle;
                panel.note = Some("Pad disconnected.".to_string());
            }
        }
    }

    fn panel(&self) -> Option<&CalPanel> {
        match &self.view {
            CalView::Open(panel) => Some(panel),
            CalView::Closed => None,
        }
    }

    fn panel_mut(&mut self) -> Option<&mut CalPanel> {
        match &mut self.view {
            CalView::Open(panel) => Some(panel),
            CalView::Closed => None,
        }
    }

    fn panel_mut_or_open(&mut self) -> &mut CalPanel {
        if let CalView::Closed = self.view {
            self.view = CalView::Open(CalPanel::default());
        }
        match &mut self.view {
            CalView::Open(panel) => panel,
            CalView::Closed => unreachable!("opened above"),
        }
    }
}

impl App {
    /// A calibration request that did not work: the sentence on the
    /// calibration page, the answer in Logs
    pub(crate) fn calibration_failed(&mut self, text: &str, answer: Result<IpcResponse, String>) {
        let raw = match answer {
            Ok(IpcResponse::Error(e)) | Err(e) => e,
            Ok(other) => format!("Unexpected answer: {other:?}"),
        };
        self.log_event(
            LogSource::Program,
            LogLevel::Error,
            "gui",
            format!("{text} ({raw})"),
        );
        self.cal.failed(text, &raw);
    }
}

impl App {
    /// The Hall Effect calibration panel: start, cancel, progress, close
    pub(crate) fn update_calibration(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::StartCalibration => {
                let epoch = self.cal.start();
                return Task::perform(
                    ipc::request(IpcRequest::StartHeCalibration),
                    move |response| Message::StartCalibrationDone(epoch, response),
                );
            }
            Message::StartCalibrationDone(epoch, res) => {
                let ok = matches!(res, Ok(IpcResponse::HeCalibrationStarted));
                if self.cal.started(epoch, ok) && !ok {
                    self.calibration_failed(
                        "The calibration did not start. Check the pad's USB cable and try again.",
                        res,
                    );
                }
            }
            Message::CancelCalibration => {
                let epoch = self.cal.cancel();
                return Task::perform(
                    ipc::request(IpcRequest::CancelHeCalibration),
                    move |response| Message::CancelCalibrationDone(epoch, response),
                );
            }
            Message::CancelCalibrationDone(epoch, res) => {
                let ok = matches!(res, Ok(IpcResponse::HeCalibrationCancelled));
                if self.cal.cancelled(epoch, ok) && !ok {
                    self.calibration_failed(
                        "The calibration could not be cancelled. Try again.",
                        res,
                    );
                }
            }
            Message::PollCalibration => {
                if !self.device_connected {
                    self.cal.pad_missing();
                    return Task::none();
                }
                let epoch = self.cal.epoch();
                return Task::perform(
                    ipc::request(IpcRequest::GetHeCalibrationProgress),
                    move |response| Message::CalibrationProgress(epoch, response),
                );
            }
            Message::CalibrationProgress(
                epoch,
                Ok(IpcResponse::HeCalibrationProgress(progress)),
            ) => {
                self.cal.progress_arrived(epoch, progress);
            }
            Message::CloseCalibration => {
                self.cal.close();
                return self.poll();
            }
            _ => {}
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opad_model::HeCalStage;

    fn at(stage: HeCalStage) -> Option<HeCalibrationProgress> {
        Some(HeCalibrationProgress {
            stage,
            ..Default::default()
        })
    }

    #[test]
    fn a_closed_panel_shows_nothing_and_takes_no_progress() {
        let mut cal = Calibration::default();
        cal.progress_arrived(cal.epoch(), at(HeCalStage::Rest));
        assert!(!cal.is_open() && cal.progress().is_none() && !cal.is_running());
    }

    #[test]
    fn start_waits_for_the_pads_first_progress() {
        let mut cal = Calibration::default();
        cal.open();
        let epoch = cal.start();
        assert!(cal.starting() && cal.is_running());
        assert!(cal.started(epoch, true));
        assert!(cal.starting(), "enqueued, not yet measuring");
        assert_eq!(cal.note(), None);
        cal.progress_arrived(epoch, at(HeCalStage::Rest));
        assert!(!cal.starting());
        assert_eq!(cal.progress().map(|p| p.stage), Some(HeCalStage::Rest));
    }

    #[test]
    fn a_refused_start_goes_back_to_the_first_step() {
        let mut cal = Calibration::default();
        cal.open();
        let epoch = cal.start();
        assert!(cal.started(epoch, false));
        cal.failed("did not start", "pad busy");
        assert!(!cal.starting() && !cal.is_running());
        assert_eq!(cal.note(), Some("did not start"));
        cal.failed("did not start", "daemon unreachable: refused");
        assert_eq!(
            cal.note(),
            Some("OPad's service did not answer. Try again in a moment.")
        );
    }

    #[test]
    fn answers_from_before_a_cancel_are_dropped() {
        let mut cal = Calibration::default();
        cal.open();
        let started = cal.start();
        let cancelled = cal.cancel();
        assert!(!cal.started(started, true));
        cal.progress_arrived(started, at(HeCalStage::Key1));
        assert!(!cal.starting() && cal.progress().is_none());
        assert!(cal.cancelled(cancelled, true));
        assert_eq!(cal.note(), Some("Calibration cancelled."));
    }

    #[test]
    fn a_lost_pad_ends_what_was_shown() {
        let mut cal = Calibration::default();
        cal.open();
        let epoch = cal.start();
        cal.progress_arrived(epoch, at(HeCalStage::Key2));
        cal.pad_missing();
        assert!(cal.progress().is_none());
        assert_eq!(cal.note(), Some("Pad disconnected."));
        let epoch = cal.start();
        cal.pad_changed();
        assert!(!cal.starting());
        cal.progress_arrived(epoch, at(HeCalStage::Rest));
        assert!(cal.progress().is_none(), "the old pad's answer");
    }

    #[test]
    fn reopening_keeps_the_step_and_clears_the_note() {
        let mut cal = Calibration::default();
        cal.open();
        let epoch = cal.start();
        cal.progress_arrived(epoch, at(HeCalStage::Key1));
        cal.failed("x", "y");
        cal.open();
        assert_eq!(cal.note(), None);
        assert!(cal.is_running());
        cal.close();
        assert!(!cal.is_open() && !cal.is_running());
    }
}
