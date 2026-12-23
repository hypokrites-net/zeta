use super::*;

struct Finished(u32);

impl JobBackend for Finished {
    fn pid(&self) -> u32 {
        self.0
    }

    fn event(&self, _: bool) -> io::Result<Option<JobState>> {
        Ok(Some(JobState::Done(0)))
    }

    fn signal(&self, _: i32) -> io::Result<()> {
        unreachable!()
    }
}

#[test]
fn pipeline_keeps_file_substitution_alive_until_the_job_is_dropped() {
    let path = crate::temp::another_name(tempfile::NamedTempFile::new)
        .unwrap()
        .into_temp_path();
    let name = path.to_path_buf();
    let retained = Arc::new(path);
    let pipeline = NativePipeline {
        leader: 1,
        last_pid: 1,
        members: Mutex::new(vec![Member::running(Finished(1), "external", None)]),
        pipefail: false,
        substitution_files: vec![retained.clone()],
    };
    drop(retained);
    assert!(name.exists());
    assert!(pipeline.has_substitution_files());
    drop(pipeline);
    assert!(!name.exists());
}

#[test]
fn superjob_keeps_pipeline_file_substitution_alive() {
    let path = crate::temp::another_name(tempfile::NamedTempFile::new)
        .unwrap()
        .into_temp_path();
    let name = path.to_path_buf();
    let subjob = NativePipeline {
        leader: 1,
        last_pid: 1,
        members: Mutex::new(vec![Member::running(Finished(1), "external", None)]),
        pipefail: false,
        substitution_files: vec![Arc::new(path)],
    };
    let superjob = Superjob::new(
        Box::new(subjob),
        Box::new(Finished(2)),
        Box::new(crate::tests::tempfile().unwrap()),
        false,
    );
    assert!(name.exists());
    assert!(superjob.has_substitution_files());
    drop(superjob);
    assert!(!name.exists());
}
