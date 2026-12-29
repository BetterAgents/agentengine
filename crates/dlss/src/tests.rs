use super::*;

#[cfg(not(all(
    feature = "dlss",
    any(target_os = "windows", target_os = "linux"),
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
#[test]
fn unavailable_before_a_project_or_adapter_is_needed() {
    use std::{
        pin::pin,
        task::{Context, Poll, Waker},
    };

    let reason = available().unwrap_err();
    assert!(reason.cause.contains("DLSS"));
    assert!(reason.fix.contains("FSR"));
    if cfg!(feature = "dlss") {
        assert!(reason.fix.contains("Windows or Linux"));
    } else {
        for prerequisite in ["dlss feature", "DLSS 310.9.16", "Vulkan", "clang"] {
            assert!(reason.fix.contains(prerequisite), "{reason}");
        }
    }
    let mut open = pin!(open(None, None, |_| panic!("a disabled build must not select an adapter")));
    let Poll::Ready(Err(fault)) = open.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("an unavailable build must fail immediately")
    };
    assert_eq!(fault, reason);
}

#[test]
fn the_application_id_is_supplied_and_never_included_in_errors() {
    let missing = project_id(None).unwrap_err();
    assert!(missing.cause.contains("Missing"));
    assert!(missing.fix.contains("AGENTENGINE_DLSS_APP_ID"));
    for raw in ["", "malformed", "00000000-0000-0000-0000-000000000000"] {
        let fault = project_id(Some(raw)).unwrap_err();
        assert!(fault.cause.contains("Invalid"));
        assert_eq!(fault.fix, missing.fix);
        assert!(raw.is_empty() || !fault.to_string().contains(raw));
    }
    let id = uuid::Uuid::from_bytes([1; 16]);
    assert_eq!(project_id(Some(&id.to_string())).unwrap(), id);
}
