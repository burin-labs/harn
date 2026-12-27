//! Lock state of the Linux Secret Service, read without asking it to unlock.
//!
//! The Secret Service protocol has no "do not prompt" flag. An unlock dialog
//! appears only when a client calls `Unlock` and then `Prompt` on the object
//! that call returns. The keyring adapter does both whenever an operation
//! touches a locked item, and blocks until somebody answers. `SearchItems`
//! and a collection's `Locked` property do neither, so this module answers
//! "would serving a credential need a prompt?" without asking for an unlock.
//!
//! The adapter searches every collection, so a credential moved out of the
//! default collection is still served from wherever it is. The probe follows
//! it: any of the service's items in a locked collection makes the store
//! locked, and so does a locked default collection, where writes go.
//!
//! Everything runs on the calling thread and is bounded by a timer. zbus 6 runs
//! a connection on the runtime of the thread inside `zruntime::block_on`, and
//! starts a helper thread only for work that outlives that call. The probe
//! drops its connection before the call returns, whether it finished or the
//! timer won, so nothing is left for a helper to run.

use std::collections::HashMap;
use std::time::Duration;

use keyring_core::Error as KeyringError;
use secret_service::{EncryptionType, SecretService};
use zbus::connection::Builder;
use zruntime::SharedRuntime;

use super::keyring::{NativeKeyringAvailability, NativeKeyringError};

/// Report whether `service`'s credentials can be read, and new ones written,
/// without an unlock prompt.
pub(super) fn secret_service_availability(
    service: &str,
    timeout: Duration,
) -> Result<NativeKeyringAvailability, NativeKeyringError> {
    availability_on_bus(Builder::session(), service, timeout)
}

fn availability_on_bus(
    bus: Builder<'_>,
    service: &str,
    timeout: Duration,
) -> Result<NativeKeyringAvailability, NativeKeyringError> {
    zruntime::block_on(async {
        // Inside `block_on` this is the calling thread's own runtime, the one
        // the connection is built on too.
        let runtime = SharedRuntime::current().map_err(unreachable_bus)?;
        let probe = Box::pin(read_availability(bus, service));
        runtime.timeout(timeout, probe).await.unwrap_or_else(|_| {
            Err(inaccessible(format!(
                "the Secret Service did not answer within {}ms",
                timeout.as_millis()
            )))
        })
    })
}

async fn read_availability(
    bus: Builder<'_>,
    service: &str,
) -> Result<NativeKeyringAvailability, NativeKeyringError> {
    let connection = bus.build().await.map_err(unreachable_bus)?;
    read_lock_state(connection, service).await
}

async fn read_lock_state(
    connection: zbus::Connection,
    service: &str,
) -> Result<NativeKeyringAvailability, NativeKeyringError> {
    let secrets = SecretService::connect_with_existing(EncryptionType::Plain, connection)
        .await
        .map_err(unreachable_bus)?;
    // The same attribute the adapter searches by, across every collection.
    let matches = secrets
        .search_items(HashMap::from([("service", service)]))
        .await
        .map_err(|error| inaccessible(format!("could not search the Secret Service: {error}")))?;
    if !matches.locked.is_empty() {
        return Ok(NativeKeyringAvailability::Locked);
    }
    let collection = match secrets.get_default_collection().await {
        Ok(collection) => collection,
        // Creating the default collection asks for a new password, which is
        // a prompt too, so a missing collection cannot serve a credential.
        Err(secret_service::Error::NoResult) => {
            return Err(inaccessible(
                "the Secret Service has no default collection".to_string(),
            ))
        }
        Err(error) => {
            return Err(inaccessible(format!(
                "could not open the default Secret Service collection: {error}"
            )))
        }
    };
    let locked = collection.is_locked().await.map_err(|error| {
        inaccessible(format!(
            "could not read the default collection's lock state: {error}"
        ))
    })?;
    Ok(if locked {
        NativeKeyringAvailability::Locked
    } else {
        NativeKeyringAvailability::Available
    })
}

fn unreachable_bus(error: impl std::fmt::Display) -> NativeKeyringError {
    inaccessible(format!("could not reach the Secret Service: {error}"))
}

fn inaccessible(detail: String) -> NativeKeyringError {
    KeyringError::NoStorageAccess(Box::new(std::io::Error::other(detail))).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::NativeKeyringUnavailable;

    fn live_threads() -> usize {
        std::fs::read_dir("/proc/self/task")
            .expect("list this process's threads")
            .count()
    }

    /// Probe the bus at `address` twice and require both to give up at the
    /// deadline without leaving a thread behind.
    ///
    /// The count is taken before the first call. A connection that outlives
    /// its call is handed to one helper thread per calling thread, so a leak
    /// from the first call would hide a leak from the second.
    fn assert_times_out_without_leaving_a_thread(address: &str) {
        let probe = || {
            availability_on_bus(
                Builder::address(address),
                "harn.availability-test",
                Duration::from_millis(200),
            )
        };

        let threads = live_threads();
        for _ in 0..2 {
            let error = probe().expect_err("a silent bus is not available");
            assert_eq!(live_threads(), threads, "a probe left a thread running");
            assert!(error.to_string().contains("did not answer"), "{error}");
            assert_eq!(
                error.unavailable_reason(),
                Some(NativeKeyringUnavailable::StorageInaccessible)
            );
        }
    }

    /// A bus that accepts the connection and then says nothing stands in for
    /// a Secret Service that stops answering. The probe must give up at its
    /// deadline and leave no thread behind.
    #[test]
    fn a_silent_bus_times_out_without_leaving_a_thread() {
        let dir = tempfile::tempdir().expect("socket dir");
        let socket = dir.path().join("bus");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind bus");
        assert_times_out_without_leaving_a_thread(&format!("unix:path={}", socket.display()));
    }

    /// A bus's side of the handshake, sent at once: the authentication
    /// answers, then the `Hello` reply that names the client `:1.1`.
    const HANDSHAKE: &[u8] = b"OK 0123456789abcdef0123456789abcdef\r\nAGREE_UNIX_FD\r\n\
        l\x02\x00\x01\x09\x00\x00\x00\x01\x00\x00\x00\x0f\x00\x00\x00\
        \x05\x01u\x00\x01\x00\x00\x00\x08\x01g\x00\x01s\x00\x00\
        \x04\x00\x00\x00:1.1\x00";

    /// The same for a bus that goes silent once connected. From there on zbus
    /// reads the socket in a task of its own, which must go with the probe
    /// rather than move to a helper thread.
    #[test]
    fn a_bus_silent_after_connecting_times_out_without_leaving_a_thread() {
        use std::io::{Read, Write};

        let dir = tempfile::tempdir().expect("socket dir");
        let socket = dir.path().join("bus");
        let listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind bus");
        let (release, released) = std::sync::mpsc::channel::<()>();
        let bus = crate::runtime_stack::spawn(move || {
            let received = [(); 2].map(|()| {
                let (mut stream, _) = listener.accept().expect("accept a probe");
                stream.write_all(HANDSHAKE).expect("answer the handshake");
                let mut received = Vec::new();
                // Ends once the probe closes its connection.
                stream.read_to_end(&mut received).expect("read the probe");
                received
            });
            // Stay up until the threads are counted, so the count holds still.
            let _ = released.recv();
            received
        });

        assert_times_out_without_leaving_a_thread(&format!("unix:path={}", socket.display()));

        drop(release);
        for received in bus.join().expect("the bus thread") {
            assert!(
                String::from_utf8_lossy(&received).contains("OpenSession"),
                "the probe never got past connecting"
            );
        }
    }

    /// The negative control: no bus at all is unavailable, with the reason.
    #[test]
    fn a_missing_bus_reports_unavailable_with_its_reason() {
        let dir = tempfile::tempdir().expect("socket dir");
        let address = format!("unix:path={}", dir.path().join("absent").display());

        let error = availability_on_bus(
            Builder::address(address.as_str()),
            "harn.availability-test",
            Duration::from_secs(5),
        )
        .expect_err("a missing bus is not available");

        assert!(
            error
                .to_string()
                .contains("could not reach the Secret Service"),
            "{error}"
        );
        assert_eq!(
            error.unavailable_reason(),
            Some(NativeKeyringUnavailable::StorageInaccessible)
        );
    }
}
