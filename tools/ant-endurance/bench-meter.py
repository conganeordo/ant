from pathlib import Path
p=Path("lab/input/ant/rust/src/push/mod.rs")
s=p.read_text()
mark="impl PushTarget {"
assert s.count(mark)==1
s=s.replace(mark,mark+'''

    // Isolated stability-lab meter; never added to the production source.
    #[cfg(feature = "stability-lab")]
    pub fn lab_queue_depth(&self) -> usize {
        PUSH_CAPACITY - self.binding.sender.capacity()
    }
''')
p.write_text(s)
p=Path("lab/input/ant/rust/Cargo.toml")
s=p.read_text()
s=s.replace('local-tls = ["dep:tokio-rustls", "dep:rcgen"]','local-tls = ["dep:tokio-rustls", "dep:rcgen"]\nstability-lab = ["local-tls"]')
p.write_text(s)
