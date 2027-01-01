//! 一次性解码请求共用进程生命周期。探测信息和首帧限制字节数，波形按块归约。
//! 诊断回放使用完全相同的命令、输出校验和清理路径，只额外观察进程句柄。
use super::*;

#[derive(Clone, Copy)]
pub(in crate::media) enum Startup {
    Normal,
    Replay,
}

pub(super) fn bounded_output(pipe: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "解码工具输出超过 {limit} 字节");
    Ok(bytes)
}

impl Startup {
    pub(super) fn capture(self, cmd: Command, stage: &str, limit: usize) -> Result<Vec<u8>> {
        self.consume(cmd, stage, move |pipe| bounded_output(pipe, limit))
    }

    /// 对可能长达数小时的音频只跨线程传递峰值或波形，避免为计量保留整段 PCM。
    pub(super) fn consume<T: Send>(
        self,
        cmd: Command,
        stage: &str,
        read: impl FnOnce(std::process::ChildStdout) -> Result<T> + Send,
    ) -> Result<T> {
        #[cfg(all(windows, feature = "metrics"))]
        if matches!(self, Self::Replay) {
            return measured(cmd, stage, read);
        }
        let mut process = Pipe::spawn(cmd)?;
        let pipe = process.child.stdout.take().context("缺少解码输出管道")?;
        let result = read(pipe)?;
        ensure!(process.child.wait()?.success(), "{stage} 处理失败");
        Ok(result)
    }
}

/// 先打开适配器再启动短命进程。管道容量可能小于一张 RGB 图，
/// 后台线程只负责读取字节，DXGI 和 WDDM 调用留在创建计量器的线程。
#[cfg(all(windows, feature = "metrics"))]
fn measured<T: Send>(
    cmd: Command,
    stage: &str,
    read: impl FnOnce(std::process::ChildStdout) -> Result<T> + Send,
) -> Result<T> {
    use crate::metrics::Meter;
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let mut meter = Meter::new()?;
    meter.prepare_decoder()?;
    meter.sample()?;
    let mut process = Pipe::spawn(cmd)?;
    let pipe = process.child.stdout.take().context("缺少诊断输出管道")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    thread::scope(move |scope| {
        let reader = scope.spawn(move || read(pipe));
        // process 属于 scope 闭包。任何提前返回都先终止生产者，再等待读端，
        // 否则超时或计量失败时，仍阻塞在 read 的线程可能使整个诊断挂起。
        while process.child.try_wait()?.is_none() {
            meter.sample_decoder(
                (&mut process.child, &mut process.meter),
                !reader.is_finished(),
            )?;
            meter.sample()?;
            ensure!(Instant::now() < deadline, "{stage} 诊断超时");
            thread::sleep(Duration::from_millis(1));
        }
        let result = reader
            .join()
            .map_err(|_| anyhow::anyhow!("读取 {stage} 输出时异常退出"))??;
        ensure!(process.child.wait()?.success(), "{stage} 处理失败");
        meter.sample()?;
        meter.report_startup(stage)?;
        Ok(result)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_checks_boundary_and_stops_at_first_excess_byte() -> Result<()> {
        assert_eq!(bounded_output(&b"rgb"[..], 3)?, b"rgb");
        let mut data = io::Cursor::new(b"rgb+trailing");
        assert!(bounded_output(&mut data, 3).is_err());
        assert_eq!(data.position(), 4);
        Ok(())
    }
}
