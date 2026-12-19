use anyhow::{Result, bail};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PoolTag {
    pub tag: String,
    pub nonpaged_bytes: u64,
    pub paged_bytes: u64,
}

#[repr(C)]
struct SystemPoolTag {
    tag: [u8; 4],
    paged_allocs: u32,
    paged_frees: u32,
    paged_used: usize,
    nonpaged_allocs: u32,
    nonpaged_frees: u32,
    nonpaged_used: usize,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, buf: *mut u8, len: u32, ret: *mut u32) -> i32;
}

const SYSTEM_POOL_TAG_INFORMATION: u32 = 22;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

fn query_all() -> Result<Vec<PoolTag>> {
    let mut size: usize = 1 << 20;
    loop {
        let mut buf = vec![0u64; size.div_ceil(8)];
        let mut ret = 0u32;
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_POOL_TAG_INFORMATION,
                buf.as_mut_ptr() as *mut u8,
                size as u32,
                &mut ret,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            size = (ret as usize).max(size) + (256 << 10);
            continue;
        }
        if status < 0 {
            bail!("NtQuerySystemInformation falhou: {status:#x}");
        }
        let base = buf.as_ptr() as *const u8;
        let count = unsafe { *(base as *const u32) } as usize;
        let entry = std::mem::size_of::<SystemPoolTag>();
        if 8 + count * entry > size {
            bail!("resposta de pool tags inconsistente");
        }
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let e = unsafe { &*(base.add(8 + i * entry) as *const SystemPoolTag) };
            out.push(PoolTag {
                tag: String::from_utf8_lossy(&e.tag).trim_end_matches('\0').to_string(),
                nonpaged_bytes: e.nonpaged_used as u64,
                paged_bytes: e.paged_used as u64,
            });
        }
        return Ok(out);
    }
}

pub fn top_tags(n: usize) -> Result<Vec<PoolTag>> {
    let mut all = query_all()?;
    all.sort_by(|a, b| b.nonpaged_bytes.cmp(&a.nonpaged_bytes));
    all.truncate(n);
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_top_tags_real() {
        let tags = top_tags(5).unwrap();
        assert_eq!(tags.len(), 5);
        assert!(tags[0].nonpaged_bytes > 0);
        assert!(tags.windows(2).all(|w| w[0].nonpaged_bytes >= w[1].nonpaged_bytes));
    }
}
