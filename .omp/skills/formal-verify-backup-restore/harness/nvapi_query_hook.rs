
// Appended by .omp/skills/formal-verify-backup-restore/check.sh to a private copy of
// nvapi-sys. The verification build resolves NVAPI functions only through the pointer
// installed with `set_query_interface`; it never loads nvapi64.dll, on any platform.
pub fn nvapi_QueryInterface(id: u32) -> ::Result<usize> {
    match QUERY_INTERFACE_CACHE.load(Ordering::Relaxed) {
        0 => Err(Status::LibraryNotFound),
        ptr => {
            let query: QueryInterfaceFn = unsafe { ::std::mem::transmute(ptr) };
            match query(id) as usize {
                0 => Err(Status::NoImplementation),
                found => Ok(found),
            }
        }
    }
}
