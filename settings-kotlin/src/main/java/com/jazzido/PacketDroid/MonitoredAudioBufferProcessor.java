package com.jazzido.PacketDroid;

import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.os.Process;
import java.io.IOException;
import java.util.Arrays;

/** Feeds the existing native AFSK decoder from a single monitored recorder. */
public final class MonitoredAudioBufferProcessor extends AudioBufferProcessor {
    public interface Monitor {
        void samples(short[] pcm, int count, AudioRecord recorder);
        void stopped();
        void failed(String message);
    }

    private static final int BUFFER_SAMPLES = 8192;
    private final Monitor monitor;
    private volatile boolean stopped;
    private AudioRecord recorder;

    public MonitoredAudioBufferProcessor(PacketCallback callback, Monitor monitor) {
        super(callback);
        this.monitor = monitor;
    }

    @Override
    public void run() {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO);
            init();
            synchronized (this) {
                if (stopped) return;
                recorder = new AudioRecord(MediaRecorder.AudioSource.MIC, 22050,
                        AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, BUFFER_SAMPLES * 2);
                if (recorder.getState() != AudioRecord.STATE_INITIALIZED) {
                    throw new IOException("Unable to initialize AFSK capture");
                }
                recorder.startRecording();
            }
            short[] pcm = new short[BUFFER_SAMPLES];
            while (!stopped) {
                int count = recorder.read(pcm, 0, pcm.length);
                if (stopped) break;
                if (count <= 0) throw new IOException("AFSK audio read failed (" + count + ")");
                monitor.samples(pcm, count, recorder);
                decode(count == pcm.length ? pcm : Arrays.copyOf(pcm, count));
            }
        } catch (Exception error) {
            if (!stopped) monitor.failed(error.toString());
        } finally {
            synchronized (this) {
                if (recorder != null) {
                    recorder.release();
                    recorder = null;
                }
            }
            monitor.stopped();
        }
    }

    @Override
    public synchronized void stopRecording() {
        stopped = true;
        if (recorder != null && recorder.getRecordingState() == AudioRecord.RECORDSTATE_RECORDING) {
            recorder.stop();
        }
    }
}
