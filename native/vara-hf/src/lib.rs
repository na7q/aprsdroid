use std::collections::VecDeque;

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JShortArray};
use jni::sys::{jbyteArray, jlong, jshortArray};
use vara_dsp::table_set::TableSet;
use verityrf_modem::{
    cq::{self, Ear, Monitor, MonitorEvent},
    kiss_bcast::broadcast_audio,
    rx::FrameRx,
};

const RATE: usize = 48_000;
const BLOCK: usize = cq::BLOCK as usize;
const HISTORY: usize = 60 * RATE;
const TABLES: TableSet = TableSet::Pre2027;

#[derive(Default)]
struct Audio {
    samples: VecDeque<f64>,
    levels: VecDeque<f64>,
    total: i64,
    noise: f64,
}

fn slice(data: &VecDeque<f64>, end: i64, from: i64, to: i64) -> Vec<f64> {
    let base = end - data.len() as i64;
    let start = from.clamp(base, end) - base;
    let stop = to.clamp(base, end) - base;
    data.range(start as usize..stop.max(start) as usize)
        .copied()
        .collect()
}

impl Audio {
    fn push(&mut self, pcm: &[i16]) {
        let new_samples = pcm.iter().map(|&sample| f64::from(sample) / 32768.0);
        self.samples.extend(new_samples);
        self.total += pcm.len() as i64;
        let level = self
            .samples
            .iter()
            .rev()
            .take(BLOCK)
            .map(|s| s * s)
            .sum::<f64>();
        let rms = (level / BLOCK as f64).sqrt();
        if rms < self.threshold() {
            self.noise += 0.05 * (rms - self.noise);
        }
        self.levels.push_back(rms);
        if self.samples.len() > HISTORY {
            self.samples.drain(..BLOCK);
            self.levels.pop_front();
        }
    }
}

impl Ear for Audio {
    fn n(&self) -> i64 {
        self.total
    }
    fn onset(&self, since: i64) -> Option<i64> {
        let end = self.total / cq::BLOCK;
        let base = end - self.levels.len() as i64;
        let start = since.div_euclid(cq::BLOCK).max(base);
        self.levels
            .iter()
            .enumerate()
            .skip((start - base) as usize)
            .find(|&(i, level)| {
                *level >= self.threshold() && (i == 0 || self.levels[i - 1] < self.threshold())
            })
            .map(|(i, _)| (base + i as i64) * cq::BLOCK)
    }
    fn audio(&self, from: i64, to: i64) -> Vec<f64> {
        slice(&self.samples, self.total, from, to)
    }
    fn threshold(&self) -> f64 {
        0.003_f64.max(self.noise * 1.7)
    }
    fn rms(&self, from: i64, to: i64) -> Vec<f64> {
        slice(&self.levels, self.total / cq::BLOCK, from, to)
    }
}

struct Receiver {
    audio: Audio,
    monitor: Monitor,
    decoder: FrameRx,
    packets: VecDeque<Vec<u8>>,
}

impl Receiver {
    fn new() -> Result<Self, String> {
        let mut decoder = FrameRx::new(cq::CQ_BW, 8, TABLES)?;
        decoder.monitor = true;
        Ok(Self {
            audio: Audio::default(),
            monitor: Monitor::new(Some(0), false, true, TABLES),
            decoder,
            packets: VecDeque::new(),
        })
    }

    fn receive(&mut self, pcm: &[i16]) {
        self.audio.push(pcm);
        for event in self
            .monitor
            .poll(&self.audio, &mut self.decoder, &|| true, false)
        {
            if let MonitorEvent::Kiss(content) = event {
                if let Some((&0, frame)) = content.split_first() {
                    self.packets.push_back(frame.to_vec());
                }
            }
        }
    }
}

// The Java audio worker exclusively owns this handle for its entire lifetime.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_aprsdroid_app_VaraHfModem_create(
    mut env: JNIEnv,
    _: JClass,
) -> jlong {
    match Receiver::new() {
        Ok(rx) => Box::into_raw(Box::new(rx)) as jlong,
        Err(error) => {
            let _ = env.throw_new("java/io/IOException", error);
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_aprsdroid_app_VaraHfModem_destroy(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    drop(unsafe { Box::from_raw(handle as *mut Receiver) });
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_aprsdroid_app_VaraHfModem_reset(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    let receiver = unsafe { &mut *(handle as *mut Receiver) };
    receiver.audio = Audio::default();
    receiver.monitor = Monitor::new(Some(0), false, true, TABLES);
    receiver.packets.clear();
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_aprsdroid_app_VaraHfModem_receive(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    pcm: JShortArray,
) {
    let mut block = [0; BLOCK];
    if env.get_short_array_region(&pcm, 0, &mut block).is_ok() {
        unsafe { &mut *(handle as *mut Receiver) }.receive(&block);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_aprsdroid_app_VaraHfModem_nextPacket(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jbyteArray {
    let rx = unsafe { &mut *(handle as *mut Receiver) };
    rx.packets
        .pop_front()
        .and_then(|packet| env.byte_array_from_slice(&packet).ok())
        .map_or(std::ptr::null_mut(), |array| array.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_aprsdroid_app_VaraHfModem_encode(
    mut env: JNIEnv,
    _: JClass,
    frame: JByteArray,
) -> jshortArray {
    let Ok(frame) = env.convert_byte_array(&frame) else {
        return std::ptr::null_mut();
    };
    let mut content = vec![0]; // KISS data on port 0, followed by the AX.25 UI frame.
    content.extend(frame);
    match broadcast_audio(&content, RATE, 0.6, TABLES) {
        Ok((audio, _, _)) => {
            let pcm: Vec<i16> = audio
                .into_iter()
                .map(|sample| (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16)
                .collect();
            let Ok(array) = env.new_short_array(pcm.len() as i32) else {
                return std::ptr::null_mut();
            };
            if env.set_short_array_region(&array, 0, &pcm).is_ok() {
                array.into_raw()
            } else {
                std::ptr::null_mut()
            }
        }
        Err(error) => {
            let _ = env.throw_new("java/io/IOException", error);
            std::ptr::null_mut()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use verityrf_modem::kiss_bcast::{Ax25, build_ax25};

    #[test]
    fn decodes_aprs_position_from_streamed_broadcast_audio() {
        let frame = build_ax25(
            &Ax25 {
                dest: "APRS".into(),
                src: "N0CALL-7".into(),
                digis: vec!["WIDE1-1".into()],
                repeated: vec![0],
                ui: true,
                info: b"!4903.50N/07201.75W-Test".to_vec(),
            },
            6,
        )
        .unwrap();
        let mut content = vec![0];
        content.extend(&frame);
        let (wave, _, _) = broadcast_audio(&content, RATE, 0.6, TABLES).unwrap();

        let mut pcm = vec![0; RATE / 2];
        pcm.extend(
            wave.into_iter()
                .map(|sample| (sample * 32767.0).round() as i16),
        );
        pcm.resize(pcm.len().next_multiple_of(BLOCK) + 2 * RATE, 0);

        let mut receiver = Receiver::new().unwrap();
        for block in pcm.chunks_exact(BLOCK) {
            receiver.receive(block);
        }
        assert_eq!(receiver.packets.pop_front(), Some(frame));
        assert!(receiver.packets.is_empty());
    }
}
