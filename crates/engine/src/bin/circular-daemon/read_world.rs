//! A published immutable prefix, separate from append/write coordination.
use crate::daemon::{authoring, ledger, platform::World};
use arc_swap::ArcSwap;
#[cfg(test)]
use std::sync::MutexGuard;
use std::sync::{Arc, Mutex};

#[cfg(test)]
use std::ops::{Deref, DerefMut};

#[derive(Clone)]
pub(crate) struct WorldRead {
    pub(crate) settings: crate::daemon::harness_settings::RootSettings,
    pub(crate) authoring: Arc<authoring::AuthoringState>,
    run_read: Option<Arc<ledger::ServerRead>>,
    pub(crate) system: crate::daemon::root_execution::Execution,
    pub(crate) state_directory: std::path::PathBuf,
}
#[derive(Clone)]
pub(crate) enum RunRead<'a> {
    Run {
        read: &'a ledger::ServerRead,
        publication: Arc<crate::kernel::system::SystemPublication>,
    },
    NoRun {
        publication: Option<Arc<crate::kernel::system::SystemPublication>>,
    },
}
impl<'a> RunRead<'a> {
    pub(crate) fn publication(&self) -> Option<&Arc<crate::kernel::system::SystemPublication>> {
        match self {
            Self::Run { publication, .. } => Some(publication),
            Self::NoRun { publication } => publication.as_ref(),
        }
    }

    pub(crate) fn from_read(read: Option<&'a ledger::ServerRead>) -> Self {
        let Some(read) = read else {
            return Self::NoRun { publication: None };
        };
        let publication = read.publication();
        match publication.applied {
            crate::kernel::system::Applied::At(_) => Self::Run { read, publication },
            crate::kernel::system::Applied::NotRestored => Self::NoRun {
                publication: Some(publication),
            },
        }
    }
    pub(crate) fn read(&self) -> Option<&'a ledger::ServerRead> {
        match self {
            Self::Run { read, .. } => Some(*read),
            Self::NoRun { .. } => None,
        }
    }
}
impl WorldRead {
    pub(crate) fn history(&self) -> crate::kernel::edit::History {
        crate::kernel::edit::History::new(self.system.read_view().map_err(|e| format!("{e:?}")))
    }
    pub(crate) fn run(&self) -> RunRead<'_> {
        RunRead::from_read(self.run_read.as_deref())
    }
    fn capture(
        world: &mut World,
        authoring: Arc<authoring::AuthoringState>,
        previous: Option<&Self>,
    ) -> Self {
        let authoring = world
            .system
            .standing()
            .and_then(|system| system.authoring.load())
            .or_else(|| previous.map(|old| old.authoring.clone()))
            .unwrap_or(authoring);
        let server = match world.system.standing() {
            Some(system) => Some(system.run.clone()),
            None => previous
                .and_then(|old| old.run_read.as_ref())
                .map(|read| Arc::new(read.frozen())),
        };
        Self {
            settings: world.settings.clone(),
            authoring,
            run_read: server,
            system: world.system.clone(),
            state_directory: world.state_directory.clone(),
        }
    }
}
pub(crate) struct SharedWorld {
    writer: Mutex<World>,
    #[cfg(test)]
    lock_attempts: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    prefix_publications: std::sync::atomic::AtomicUsize,
    prefix: ArcSwap<WorldRead>,
    session_wakes: Mutex<Vec<std::sync::Weak<engine::wake::Wake>>>,
}
#[cfg(test)]
thread_local! {
    static THREAD_WORLD_LOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static THREAD_WORLD_HELD: std::cell::Cell<u128> = const { std::cell::Cell::new(0) };
}
impl SharedWorld {
    #[cfg(test)]
    pub(crate) fn thread_lock_attempts() -> usize {
        THREAD_WORLD_LOCKS.get()
    }
    #[cfg(test)]
    pub(crate) fn thread_world_held_ns() -> u128 {
        THREAD_WORLD_HELD.get()
    }
    #[cfg(test)]
    fn note_world_held(duration: std::time::Duration) {
        THREAD_WORLD_HELD.set(THREAD_WORLD_HELD.get() + duration.as_nanos());
    }
    #[cfg(test)]
    fn note_world_lock(&self) {
        THREAD_WORLD_LOCKS.set(THREAD_WORLD_LOCKS.get() + 1);
        self.lock_attempts
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(test)]
    fn note_prefix_publication(&self) {
        self.prefix_publications
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(test)]
    pub(crate) fn prefix_publications(&self) -> usize {
        self.prefix_publications
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn new(mut world: World, authoring: Arc<authoring::AuthoringState>) -> Self {
        let read = WorldRead::capture(&mut world, authoring, None);
        let prefix = ArcSwap::from_pointee(read);
        Self {
            writer: Mutex::new(world),
            prefix,
            #[cfg(test)]
            lock_attempts: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            prefix_publications: std::sync::atomic::AtomicUsize::new(0),
            session_wakes: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn register_publication_wake(&self, wake: &std::sync::Arc<engine::wake::Wake>) {
        let mut wakes = self
            .session_wakes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        wakes.retain(|registered| registered.strong_count() > 0);
        wakes.push(std::sync::Arc::downgrade(wake));
    }

    /// The root lifetime thread alone consumes failed custody. Admission and health
    /// already see the recorder/task notice before this World ownership transfer.
    pub(crate) fn take_failed_execution(&self) -> Option<crate::daemon::root_execution::Execution> {
        let execution = self.prefix.load().system.clone();
        execution.failure()?;
        if let crate::daemon::root_execution::Execution::Failed(_) = execution {
            return execution.take_reclaim();
        }
        let previous = self.read();
        let mut world = self.writer.lock().expect("daemon world poisoned");
        if let Some(failure) = world.system.failure() {
            world.system.fail(failure);
        }
        self.prefix.store(Arc::new(WorldRead::capture(
            &mut world,
            previous.authoring.clone(),
            Some(&previous),
        )));
        drop(world);
        self.prefix.load().system.take_reclaim()
    }

    pub(crate) fn fail(&self, failure: crate::daemon::root_execution::Failure) {
        let previous = self.read();
        let mut world = self.writer.lock().expect("daemon world poisoned");
        world.system.fail(failure);
        self.prefix.store(Arc::new(WorldRead::capture(
            &mut world,
            previous.authoring.clone(),
            Some(&previous),
        )));
    }

    /// The execution this root last published. Unlike [`Self::read`], it never catches
    /// a journal read up: a list reader needs the execution, not its records.
    pub(crate) fn execution(&self) -> crate::daemon::root_execution::Execution {
        self.prefix.load().system.clone()
    }

    pub(crate) fn close_edit(&self) {
        let world = self.writer.lock().expect("daemon world poisoned");
        if let Some(door) = &world.edit_door {
            door.close();
        }
    }

    /// The shutdown thread takes its one drain receiver under the World writer.
    /// All waiting and System's Shutdown happen after this ownership transfer.
    pub(crate) fn take_edit_door(&self) -> Option<crate::kernel::capability::EditDoor> {
        self.writer
            .lock()
            .expect("daemon world poisoned")
            .edit_door
            .take()
    }

    pub(crate) fn system_end(&self) -> Option<Arc<crate::kernel::system::FatalEnd>> {
        self.prefix
            .load()
            .system
            .standing()
            .map(|system| system.pipeline.fatal_end())
    }

    pub(crate) fn edit_end(&self) -> Option<Arc<crate::kernel::edit::EditEnd>> {
        self.prefix
            .load()
            .system
            .standing()
            .map(|system| system.edit_end.clone())
    }

    pub(crate) fn wake_sessions(&self) {
        let wakes = self
            .session_wakes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for registered in wakes.iter() {
            if let Some(wake) = registered.upgrade() {
                wake.notify();
            }
        }
    }
    /// Atomic Arc acquisition; never acquires or probes the world writer mutex.
    pub(crate) fn read(&self) -> Arc<WorldRead> {
        let world = self.prefix.load_full();
        let authoring = world
            .system
            .standing()
            .and_then(|system| system.authoring.load());
        let server = world
            .run_read
            .as_ref()
            .and_then(|server| server.caught_up())
            .map(Arc::new);
        match (authoring, server) {
            (None, None) => world,
            (authoring, server) => Arc::new(WorldRead {
                authoring: authoring.unwrap_or_else(|| world.authoring.clone()),
                run_read: server.or_else(|| world.run_read.clone()),
                ..(*world).clone()
            }),
        }
    }
    #[cfg(test)]
    pub(crate) fn lock(&self) -> Result<WriteGuard<'_>, &'static str> {
        #[cfg(test)]
        self.note_world_lock();
        self.writer
            .lock()
            .map(|guard| WriteGuard {
                acquired: std::time::Instant::now(),
                guard,
                prefix: &self.prefix,
                publications: &self.prefix_publications,
            })
            .map_err(|_| "daemon world poisoned")
    }
    #[cfg(test)]
    pub(crate) fn lock_attempts(&self) -> usize {
        self.lock_attempts
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(test)]
    pub(crate) fn try_lock(&self) -> Result<WriteGuard<'_>, &'static str> {
        self.writer
            .try_lock()
            .map(|guard| WriteGuard {
                acquired: std::time::Instant::now(),
                guard,
                prefix: &self.prefix,
                publications: &self.prefix_publications,
            })
            .map_err(|_| "world unavailable")
    }
}
#[cfg(test)]
pub(crate) struct WriteGuard<'a> {
    guard: MutexGuard<'a, World>,
    acquired: std::time::Instant,
    prefix: &'a ArcSwap<WorldRead>,
    publications: &'a std::sync::atomic::AtomicUsize,
}
#[cfg(test)]
impl Deref for WriteGuard<'_> {
    type Target = World;
    fn deref(&self) -> &World {
        &self.guard
    }
}
#[cfg(test)]
impl DerefMut for WriteGuard<'_> {
    fn deref_mut(&mut self) -> &mut World {
        &mut self.guard
    }
}
#[cfg(test)]
impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        let old = self.prefix.load_full();
        self.publications
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.prefix.store(Arc::new(WorldRead::capture(
            &mut self.guard,
            old.authoring.clone(),
            Some(&old),
        )));
        SharedWorld::note_world_held(self.acquired.elapsed());
    }
}

#[path = "input_owners.rs"]
mod input_owners;
