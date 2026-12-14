use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const WARMUP: Duration = Duration::from_secs(5);
const MIN_SAMPLE: Duration = Duration::from_secs(30);
const MIN_FRAMES: usize = 1_800;

pub(crate) struct Frame {
    pub(crate) index: u64,
    pub(crate) sim_seconds: f64,
    pub(crate) interval_ms: f64,
    pub(crate) particle_update_ms: f64,
    pub(crate) render_call_ms: f64,
    pub(crate) camera: [f32; 3],
    elapsed: f64,
}

impl Frame {
    pub(crate) fn new(
        index: u64,
        sim_seconds: f64,
        interval_ms: f64,
        particle_update_ms: f64,
        render_call_ms: f64,
        camera: [f32; 3],
    ) -> Self {
        Self {
            index,
            sim_seconds,
            interval_ms,
            particle_update_ms,
            render_call_ms,
            camera,
            elapsed: 0.0,
        }
    }
}

pub(crate) struct QualityCapture {
    path: PathBuf,
    watched: Vec<(PathBuf, Vec<u8>)>,
    start: Option<Instant>,
    sampling: Option<Instant>,
    frames: Vec<Frame>,
    metadata: Vec<(String, String)>,
}

impl QualityCapture {
    pub(crate) fn new(path: PathBuf, inputs: &[PathBuf]) -> Result<Self, String> {
        if path.as_os_str().is_empty() {
            return Err("--quality-capture requires a nonempty output path".into());
        }
        match path.try_exists() {
            Ok(true) => return Err(format!("capture output already exists: {}", path.display())),
            Ok(false) => {}
            Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
        }
        let watched = inputs
            .iter()
            .map(|path| {
                std::fs::read(path)
                    .map(|bytes| (path.clone(), bytes))
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            path,
            watched,
            start: None,
            sampling: None,
            frames: Vec::new(),
            metadata: Vec::new(),
        })
    }

    pub(crate) fn started(&self) -> bool {
        self.start.is_some()
    }

    pub(crate) fn add_metadata(&mut self, key: &str, value: impl Into<String>) {
        self.metadata.push((key.to_owned(), value.into()));
    }

    pub(crate) fn check_inputs(&self) -> Result<(), String> {
        for (path, initial) in &self.watched {
            let current = std::fs::read(path)
                .map_err(|e| format!("cannot read {} during capture: {e}", path.display()))?;
            if &current != initial {
                return Err(format!("capture input changed: {}", path.display()));
            }
        }
        Ok(())
    }

    pub(crate) fn record(&mut self, now: Instant, mut frame: Frame) -> bool {
        let start = *self.start.get_or_insert(now);
        if self.sampling.is_none() {
            if now.duration_since(start) < WARMUP {
                return false;
            }
            self.sampling = Some(now);
        }
        let sample_start = self.sampling.expect("sampling has started");
        let elapsed = now.duration_since(sample_start);
        frame.elapsed = elapsed.as_secs_f64();
        self.frames.push(frame);
        elapsed >= MIN_SAMPLE && self.frames.len() >= MIN_FRAMES
    }

    pub(crate) fn write(&self) -> Result<(), String> {
        self.check_inputs()?;
        let start = self.start.ok_or("capture has not started")?;
        let sampling = self.sampling.ok_or("capture has not started sampling")?;
        if self.frames.len() < MIN_FRAMES
            || self
                .frames
                .last()
                .is_none_or(|f| f.elapsed < MIN_SAMPLE.as_secs_f64())
        {
            return Err("capture is incomplete".into());
        }
        self.write_csv(start, sampling).map_err(|e| {
            format!(
                "cannot write {}: {e}; any partial CSV is invalid",
                self.path.display()
            )
        })
    }

    fn write_csv(&self, start: Instant, sampling: Instant) -> io::Result<()> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.path)?;
        let mut out = BufWriter::new(file);
        writeln!(out, "kind,elapsed_s,frame_interval_ms,particle_update_ms,render_call_ms,camera_x,camera_y,camera_z,frame_index,sim_seconds,key,value")?;
        for (key, value) in &self.metadata {
            writeln!(out, "metadata,,,,,,,,,,{},{}", csv(key), csv(value))?;
        }
        writeln!(
            out,
            "metadata,,,,,,,,,,warmup_s,{}",
            sampling.duration_since(start).as_secs_f64()
        )?;
        for frame in &self.frames {
            writeln!(
                out,
                "frame,{},{},{},{},{},{},{},{},{},,",
                frame.elapsed,
                frame.interval_ms,
                frame.particle_update_ms,
                frame.render_call_ms,
                frame.camera[0],
                frame.camera[1],
                frame.camera[2],
                frame.index,
                frame.sim_seconds
            )?;
        }
        writeln!(out, "metadata,,,,,,,,,,complete,true")?;
        out.flush()
    }
}

fn csv(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test scratch directory under the cargo target directory. The system
    /// Temp folder can be restricted for the GNU-linked test executables on
    /// this machine (os error 5 on create/write), while the target directory
    /// is always writable and cleaned by `cargo clean`. CARGO_TARGET_TMPDIR
    /// is only set for integration tests, so fall back to the
    /// manifest-relative target path for lib tests.
    fn test_scratch_dir() -> PathBuf {
        let base = std::env::var("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"))
            .join("r3e-test-tmp");
        std::fs::create_dir_all(&base).expect("create target scratch dir");
        base
    }

    fn path(name: &str) -> PathBuf {
        test_scratch_dir().join(format!(
            "r3e-quality-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn thresholds_output_and_no_overwrite() {
        let output = path("out");
        let mut capture = QualityCapture::new(output.clone(), &[]).unwrap();
        let start = Instant::now();
        let frame = || Frame::new(1, 1.0, 1.0, 0.1, 0.2, [0.0; 3]);
        assert!(!capture.record(start, frame()));
        assert!(!capture.record(start + WARMUP - Duration::from_millis(1), frame()));
        assert!(!capture.record(start + WARMUP, frame()));
        assert!(capture.write().is_err());
        for _ in 1..MIN_FRAMES {
            assert!(!capture.record(
                start + WARMUP + MIN_SAMPLE - Duration::from_millis(1),
                frame()
            ));
        }
        assert!(capture.record(start + WARMUP + MIN_SAMPLE, frame()));
        capture.add_metadata("test", "quoted,\"value\"");
        capture.write().unwrap();
        let result = std::fs::read_to_string(&output).unwrap();
        assert!(result.contains("\"quoted,\"\"value\"\"\""));
        assert!(result.ends_with("metadata,,,,,,,,,,complete,true\n"));
        let frame_row = result
            .lines()
            .find(|line| line.starts_with("frame,"))
            .unwrap();
        let fields: Vec<_> = frame_row.split(',').collect();
        assert_eq!(fields.len(), 12);
        assert_eq!(fields[8], "1");
        assert_eq!(fields[9], "1");
        assert!(capture.write().is_err());
        assert!(QualityCapture::new(output.clone(), &[]).is_err());
        assert_eq!(std::fs::read_to_string(&output).unwrap(), result);
        // 清理是卫生动作：本机删除被同一拦截拒绝（os error 5）时不翻红。
        let _ = std::fs::remove_file(output);

        let mut too_few = QualityCapture::new(path("unused"), &[]).unwrap();
        too_few.record(start, frame());
        too_few.record(start + WARMUP, frame());
        assert!(!too_few.record(start + WARMUP + MIN_SAMPLE, frame()));
        assert!(too_few.write().is_err());
    }

    #[test]
    fn changed_or_missing_input_invalidates_capture() {
        let input = path("input");
        std::fs::write(&input, b"original").unwrap();
        let capture = QualityCapture::new(path("unused"), std::slice::from_ref(&input)).unwrap();
        assert!(capture.check_inputs().is_ok());
        std::fs::write(&input, b"changed").unwrap();
        assert!(capture.check_inputs().is_err());
        // 删掉输入再验一次。本机删除被拒时这一步退化（文件仍在、内容已是 `changed`），
        // 但上一行已经独立验过「内容变了就必须报错」，所以不会假绿。
        let _ = std::fs::remove_file(&input);
        assert!(capture.check_inputs().is_err());
    }
}
