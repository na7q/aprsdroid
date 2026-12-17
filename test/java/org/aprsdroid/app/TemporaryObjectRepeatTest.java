package org.aprsdroid.app;

import org.junit.Test;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class TemporaryObjectRepeatTest {
    @Test
    public void waitsForTheFirstIntervalAndStopsAtTheDeadline() {
        ObjectRepeatSchedule repeat = new ObjectRepeatSchedule(100L, 450L, 50L);
        assertFalse(repeat.advance(149L));
        assertTrue(repeat.advance(150L));
        assertEquals(250L, repeat.getNextAt());
        assertFalse(repeat.advance(450L));
    }

    @Test
    public void lateWakeupSkipsMissedRepeatsInsteadOfSendingABurst() {
        ObjectRepeatSchedule repeat = new ObjectRepeatSchedule(100L, 1000L, 0L);
        assertTrue(repeat.advance(470L));
        assertEquals(500L, repeat.getNextAt());
        assertFalse(repeat.advance(470L));
    }

    @Test
    public void savedIntervalContinuesAfterATemporaryRepeatWouldExpire() {
        ObjectRepeatSchedule repeat = new ObjectRepeatSchedule(60000L, Long.MAX_VALUE, 0L);
        assertTrue(repeat.advance(60000L));
        assertTrue(repeat.advance(3600000L));
        assertEquals(3660000L, repeat.getNextAt());
    }

    @Test
    public void supportsCustomIntervalAndDurationOutsideThePresets() {
        long minute = 60000L;
        ObjectRepeatSchedule repeat = new ObjectRepeatSchedule(37 * minute, 151 * minute, 0L);
        assertFalse(repeat.advance(36 * minute));
        assertTrue(repeat.advance(37 * minute));
        assertEquals(74 * minute, repeat.getNextAt());
        assertFalse(repeat.advance(151 * minute));
    }

    @Test
    public void decayDoublesAfterEachSendAndDoesNotCountTimeOffline() {
        ObjectDecaySchedule decay = new ObjectDecaySchedule(30, 3, 0L);
        assertEquals(30000L, decay.getNextAt());
        decay.defer(30000L);
        assertEquals(3, decay.getRemaining());
        assertEquals(45000L, decay.getNextAt());
        decay.sent(45000L);
        assertEquals(105000L, decay.getNextAt());
        decay.sent(150000L);
        assertEquals(270000L, decay.getNextAt());
        decay.sent(270000L);
        assertEquals(0, decay.getRemaining());
    }

    @Test
    public void resendRefreshesOnlyTheUtcTimestamp() {
        PublishedObject entry = new PublishedObject("N0CALL-7", "CLUB", ";CLUB     *010000z4930.00N/12315.00WoNet");
        assertEquals(";CLUB     *011234z4930.00N/12315.00WoNet", entry.withTimestamp(45240000L));
        assertEquals("N0CALL-7:CLUB", entry.getKey());
    }
}
