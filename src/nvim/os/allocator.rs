use std::ffi::c_int;

unsafe extern "C" {
    fn mallopt(parameter: c_int, value: c_int) -> c_int;
}

const ALLOCATOR_ENV: [&str; 8] = [
    "MALLOC_MMAP_THRESHOLD_",
    "MALLOC_MMAP_MAX_",
    "MALLOC_TRIM_THRESHOLD_",
    "MALLOC_TOP_PAD_",
    "MALLOC_ARENA_MAX",
    "MALLOC_ARENA_TEST",
    "MALLOC_PERTURB_",
    "MALLOC_CHECK_",
];

pub(crate) fn init() {
    if ALLOCATOR_ENV
        .iter()
        .any(|name| std::env::var_os(name).is_some())
        || std::env::var_os("GLIBC_TUNABLES").is_some_and(|value| {
            value
                .to_string_lossy()
                .split(':')
                .any(|setting| setting.starts_with("glibc.malloc."))
        })
    {
        return;
    }

    // Small surviving allocations can pin large freed buffers when glibc
    // raises its mmap threshold after earlier completion or API results.
    const M_MMAP_THRESHOLD: c_int = -3;
    const THRESHOLD: c_int = 128 * 1024;
    // SAFETY: mallopt takes numeric tuning parameters and retains no Rust data.
    // Tuning is best effort when a different allocator is interposed.
    unsafe {
        mallopt(M_MMAP_THRESHOLD, THRESHOLD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    struct Mallinfo {
        arena: c_int,
        ordblks: c_int,
        smblks: c_int,
        hblks: c_int,
        hblkhd: c_int,
        usmblks: c_int,
        fsmblks: c_int,
        uordblks: c_int,
        fordblks: c_int,
        keepcost: c_int,
    }

    unsafe extern "C" {
        fn mallinfo() -> Mallinfo;
    }

    fn mapped_regions() -> c_int {
        // SAFETY: mallinfo returns an initialized value without retaining data.
        // Only its region count is used, not the limited-width byte counters.
        unsafe { mallinfo().hblks }
    }

    #[test]
    fn large_buffers_stay_separate_and_honor_overrides() {
        const MODE: &str = "NERO_TEST_ALLOCATOR_CHILD";
        if let Ok(mode) = std::env::var(MODE) {
            init();
            drop(std::hint::black_box(Vec::<u8>::with_capacity(
                8 * 1024 * 1024,
            )));
            let before = mapped_regions();
            let buffer = std::hint::black_box(Vec::<u8>::with_capacity(1024 * 1024));
            let after = mapped_regions();
            drop(buffer);
            assert_eq!(after - before, c_int::from(mode == "default"), "{mode}");
            return;
        }

        for mode in ["default", "legacy", "tunables"] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "os::allocator::tests::large_buffers_stay_separate_and_honor_overrides",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(MODE, mode)
                .env_remove("GLIBC_TUNABLES")
                .env_remove("LD_PRELOAD");
            for name in ALLOCATOR_ENV {
                child.env_remove(name);
            }
            match mode {
                "legacy" => {
                    child.env("MALLOC_MMAP_THRESHOLD_", "33554432");
                }
                "tunables" => {
                    child.env("GLIBC_TUNABLES", "glibc.malloc.mmap_threshold=33554432");
                }
                _ => {}
            }
            let output = child.output().unwrap();
            assert!(
                output.status.success(),
                "{mode}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
        }
    }
}
