package org.aprsdroid.app;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class BroadcastRepeatTest {
    @Test
    public void legacyRowsSendOnce() {
        BroadcastRepeat repeat = BroadcastRepeat.Companion.restore(new int[] {0, 0, 0});
        assertFalse(repeat.finished(0));
        assertTrue(repeat.finished(1));
    }

    @Test
    public void decayCountsRepeatsAfterTheInitialSend() {
        BroadcastRepeat repeat = new BroadcastRepeat(BroadcastRepeat.Mode.DECAY, 30, 3);
        assertEquals(30000L, repeat.delay(1));
        assertEquals(60000L, repeat.delay(2));
        assertEquals(120000L, repeat.delay(3));
        assertFalse(repeat.finished(3));
        assertTrue(repeat.finished(4));
    }

    @Test
    public void temporaryScheduleRequiresTimeForARepeat() {
        BroadcastRepeat invalid = BroadcastRepeat.Companion.restore(
            new int[] {BroadcastRepeat.Mode.TEMP.ordinal(), 60, 1});
        assertEquals(BroadcastRepeat.Mode.OFF, invalid.getMode());

        BroadcastRepeat valid = BroadcastRepeat.Companion.restore(
            new int[] {BroadcastRepeat.Mode.TEMP.ordinal(), 60, 2});
        assertEquals(BroadcastRepeat.Mode.TEMP, valid.getMode());
        assertEquals(60000L, valid.delay(3));
        assertFalse(valid.finished(3));
    }
    @Test
    public void offCanSendExactlyOneDuplicateAfterThirtySeconds() {
        BroadcastRepeat repeat = BroadcastRepeat.Companion.restore(
            new int[] {BroadcastRepeat.Mode.OFF.ordinal(), 0, 0, 1});
        assertFalse(repeat.finished(0));
        assertFalse(repeat.finished(1));
        assertEquals(30000L, repeat.delay(1));
        assertTrue(repeat.finished(2));
        assertTrue(BroadcastRepeat.Companion.restore(repeat.state()).getExtraSend());
    }

    @Test
    public void tempIgnoresTheDuplicateFlagFromThePreviousTestBuild() {
        BroadcastRepeat repeat = BroadcastRepeat.Companion.restore(
            new int[] {BroadcastRepeat.Mode.TEMP.ordinal(), 120, 10, 1});
        assertFalse(repeat.getExtraSend());
        assertEquals(120000L, repeat.delay(1));
    }
}
