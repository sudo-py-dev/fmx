//! Looking at files without holding the window: a network folder or a sleeping
//! disk can take many seconds to answer.

use std::collections::VecDeque;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use crate::queue::Notifier;

/// How long the window waits for an answer. A normal disk needs less, so the
/// answer shows in the same frame.
const PATIENCE: Duration = Duration::from_millis(30);

/// What is done with the disk, given what is known when its turn comes.
type Work<I, T> = Box<dyn FnOnce(I) -> T + Send>;

/// Work that runs in the background, one after the other, in order.
pub struct Line<I, T> {
    waiting: VecDeque<Work<I, T>>,
    running: Option<mpsc::Receiver<T>>,
    notify: Notifier,
}

impl<I: Send + 'static, T: Send + 'static> Line<I, T> {
    /// `notify` is called when an answer is ready to be taken.
    pub fn new(notify: Notifier) -> Self {
        Self {
            waiting: VecDeque::new(),
            running: None,
            notify,
        }
    }

    pub fn push(&mut self, work: impl FnOnce(I) -> T + Send + 'static) {
        self.waiting.push_back(Box::new(work));
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some() || !self.waiting.is_empty()
    }

    /// The next answer, if there is one. Starts the next work with `input`.
    pub fn poll(&mut self, input: impl FnOnce() -> I) -> Option<T> {
        let patience = if self.running.is_none() {
            let work = self.waiting.pop_front()?;
            self.running = Some(self.start(work, input()));
            PATIENCE
        } else {
            Duration::ZERO
        };
        match self.running.as_ref()?.recv_timeout(patience) {
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            answer => {
                self.running = None;
                answer.ok()
            }
        }
    }

    fn start(&self, work: Work<I, T>, input: I) -> mpsc::Receiver<T> {
        let (tx, rx) = mpsc::channel();
        let notify = Arc::clone(&self.notify);
        std::thread::spawn(move || {
            let answer = work(input);
            // Nobody listens any more when the window is gone.
            if tx.send(answer).is_ok() {
                notify();
            }
        });
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn work_never_holds_the_window_and_keeps_its_order() {
        let mut line = Line::new(Arc::new(|| {}));
        let (open, gate) = mpsc::channel::<()>();
        line.push(move |name: &str| {
            let _ = gate.recv();
            format!("slow {name}")
        });
        line.push(|name| format!("quick {name}"));
        let started = Instant::now();
        assert_eq!(line.poll(|| "first"), None);
        assert_eq!(line.poll(|| "never used"), None);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(line.is_busy());
        open.send(()).unwrap();
        let mut answers = Vec::new();
        while line.is_busy() {
            answers.extend(line.poll(|| "second"));
        }
        assert_eq!(answers, ["slow first", "quick second"]);
    }

    #[test]
    fn work_that_panics_does_not_block_the_line() {
        let mut line = Line::new(Arc::new(|| {}));
        line.push(|()| panic!("on purpose"));
        line.push(|()| 2);
        let mut answers = Vec::new();
        while line.is_busy() {
            answers.extend(line.poll(|| ()));
        }
        assert_eq!(answers, [2]);
    }
}
