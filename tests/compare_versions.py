from pathlib import Path
import subprocess

base = 'ba313c49a6d0c6172ce7c211b0eb7196c6e20663'
def src(path, prior):
    path = 'crates/akamkd-' + path + '.rs'
    if prior:
        return subprocess.check_output(['git', 'show', base + ':' + path]).decode().replace('\r\n','\n')
    return Path(path).read_text(encoding="utf-8")
def cut(s, start, end):
    return s[s.index(start):s.index(end, s.index(start) + 1)]
def module(name, body):
    return f'mod {name} {{\n' + body + '\n}\n'
out = '#![allow(dead_code, unused_imports)]\n'
out += module('ranges', src('vk/src/vk/texture_heap/ranges',False))
out += module('reclaim',src('vk/src/vk/arena/reclaim',False))
out += module('fast_hash',src('vk/src/fast_hash',False))
out += cut(src('gpu/src/d3d12x/streamed_textures',False),'pub struct CopyRange', 'pub struct Landed')
out += 'use std::sync::Arc;\n'
for prior, name in [(True,'old'),(False,'new')]:
    stage = src('gpu/src/d3d12x/host_textures/staging',prior)
    pool = '''use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex,MutexGuard,PoisonError};
use std::time::{Duration,Instant};
use crate::ranges::{Fit,Place,Ranges};
'''
    if not prior:
        pool += module('idle',src('gpu/src/d3d12x/host_textures/staging/idle',False))
    pool += cut(stage,'pub(super) const BLOCK:', 'const HOST: u32')
    pool += stage[stage.index('#[must_use = "a staging range'):]
    insert = '''
    #[test]
    fn simulated_host_burst() {
        let pool = Pool::new(Arc::new(Host::default()));
        let mut batch = Vec::new();
        for _ in 0..8 {
            batch.push(pool.take(BLOCK, BLOCK).unwrap());
        }
        let live = batch.pop().unwrap();
        for r in batch { pool.give(r); }
        assert_eq!(pool.stats().used_bytes,BLOCK);
        let before = pool.stats().block_bytes;
        SIMULATE
        println!("RESULT NAME staging reserved before={} after={} active={} frees={}",
            before,pool.stats().block_bytes,pool.stats().used_bytes,pool.stats().frees);
        assert_eq!(pool.stats().used_bytes,BLOCK);
        assert_eq!(pool.stats().blocks, EXPECTED);
        pool.give(live);
        let again = pool.take(BLOCK, BLOCK).unwrap();
        pool.give(again);
    }
    '''.replace('NAME',name).replace('EXPECTED','8' if prior else '1').replace('SIMULATE','' if prior else '''
        let now=Instant::now();
        for t in [6,8,10,12] {
            pool.trim_idle(512<<20,now+Duration::from_secs(t));
        }''')
    pool = pool[:pool.rindex('}')] + insert + '}\n'
    out += module(name+'_pool',pool)
    send = src('gpu/src/d3d12x/host_textures/send',prior)
    plan = '''use std::{cell::Cell,collections::HashMap,hash::BuildHasherDefault,sync::Arc};
use super::{Op,CopyRange,fast_hash::FastHasher};
'''
    plan += cut(send,'#[derive(Clone, Debug, PartialEq, Eq)]\npub(super) enum Step', 'impl HostTextures {')
    plan += send[send.index('#[cfg(test)]\nmod tests {'):]
    out += module(name+'_plan',plan)
    arena = src('vk/src/vk/arena',prior)
    impl = cut(arena, '    pub fn reclaim_chunks(', '    pub fn settle(')
    out += module(name+'_arena','''
use super::{Table, VkDeviceMemory};
use std::collections::HashMap;
pub fn run(table:&mut Table) -> Vec<u64> {
''' + impl[impl.index('{')+1:impl.rindex('}')].replace('self', 'table').replace('keep_spare','1usize') + '}')
out += '''
type VkDeviceMemory = u64;
struct Piece { memory: u64 }
struct Table {
    chunks: std::collections::HashMap<u64,usize>,
    free: Vec<Piece>,
    reclaim: reclaim::Scan,
}
fn measure(mut f: impl FnMut(), n: u128) -> u128 {
    use std::time::Instant;
    let mut samples=[0u128;7];
    for s in &mut samples {
        let t=Instant::now();
        for _ in 0..n { f(); }
        *s=t.elapsed().as_nanos()/n;
    }
    samples.sort_unstable();
    samples[3]
}
#[test]
fn same_host_cpu_sample() {
    use std::hint::black_box;
    let mut table=Table{
        chunks: (0..16).map(|id|(id,1024)).collect(),
        free: (0..4096).map(|i|Piece{memory:i%16}).collect(),
        reclaim:reclaim::Scan::default(),
    };
    table.reclaim.stock(1024);
    assert!(old_arena::run(&mut table).is_empty());
    assert!(new_arena::run(&mut table).is_empty());
    let before=measure(||{black_box(old_arena::run(black_box(&mut table)));},2000);
    let after=measure(||{black_box(new_arena::run(black_box(&mut table)));},2000);
    println!("RESULT stable free list 4096 pages median ns/call old={before} new={after}");
    let t=Arc::new(1u32);
    let ops=[Op::Upload{into:t.clone(),upload:()},Op::Shows{handle:1,first:0,texture:t}];
    let before=measure(||{black_box(old_plan::plan(black_box(&ops),|_|false));},200000);
    let after=measure(||{black_box(new_plan::plan(black_box(&ops),|_|false));},200000);
    println!("RESULT single texture upload and show median ns/call old={before} new={after}");
}
'''
Path('comparison.rs').write_text(out, encoding='utf8')
