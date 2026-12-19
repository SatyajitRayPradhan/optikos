use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

use optikos_core::error::{OptikosError, OptikosResult};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};

type WorkerJob = Box<dyn FnOnce(&IUIAutomation) + Send + 'static>;

/// Dedicated COM Multi-Threaded Apartment (MTA) worker thread owning the
/// `IUIAutomation` singleton and executing UIA calls off caller threads (SPEC §10.1.A).
pub struct MtaWorker {
    tx: Option<Sender<WorkerJob>>,
    join: Option<JoinHandle<()>>,
}

impl MtaWorker {
    /// Spawns the background MTA thread, initializes COM, and creates `CUIAutomation`.
    pub fn spawn() -> OptikosResult<Self> {
        let (tx, rx) = mpsc::channel::<WorkerJob>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<OptikosResult<()>>(1);

        let join = thread::Builder::new()
            .name("optikos-win-mta".to_owned())
            .spawn(move || {
                let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let uia: IUIAutomation =
                    match unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) } {
                        Ok(instance) => instance,
                        Err(err) => {
                            let _ = ready_tx.send(Err(OptikosError::Driver(format!(
                                "CoCreateInstance(CUIAutomation) failed on MTA worker: {err}"
                            ))));
                            if initialized.is_ok() {
                                unsafe { CoUninitialize() };
                            }
                            return;
                        }
                    };

                let _ = ready_tx.send(Ok(()));

                while let Ok(job) = rx.recv() {
                    job(&uia);
                }

                drop(uia);
                if initialized.is_ok() {
                    unsafe { CoUninitialize() };
                }
            })
            .map_err(|e| OptikosError::Driver(format!("failed to spawn MTA worker thread: {e}")))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                tx: Some(tx),
                join: Some(join),
            }),
            Ok(Err(err)) => {
                let _ = join.join();
                Err(err)
            }
            Err(_) => {
                let _ = join.join();
                Err(OptikosError::Driver(
                    "MTA worker thread exited before signaling readiness".into(),
                ))
            }
        }
    }

    /// Executes `f` synchronously on the dedicated MTA worker thread and returns its result.
    pub fn run<F, R>(&self, f: F) -> OptikosResult<R>
    where
        F: FnOnce(&IUIAutomation) -> OptikosResult<R> + Send + 'static,
        R: Send + 'static,
    {
        let tx = self
            .tx
            .as_ref()
            .ok_or_else(|| OptikosError::Driver("MTA worker has already shut down".into()))?;
        let (resp_tx, resp_rx) = mpsc::sync_channel::<OptikosResult<R>>(1);
        let job: WorkerJob = Box::new(move |uia| {
            let _ = resp_tx.send(f(uia));
        });
        tx.send(job)
            .map_err(|_| OptikosError::Driver("MTA worker channel disconnected".into()))?;
        resp_rx
            .recv()
            .map_err(|_| OptikosError::Driver("MTA worker dropped response channel".into()))?
    }
}

impl Drop for MtaWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}