package org.aprsdroid.app;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

public class DigipeaterServiceTests {
    private static final String CALL = "N0CALL-10";
    private static final String ALIASES = "WIDE1,WIDE2";

    @Test
    public void advancesTheFirstUnusedConfiguredHop() {
        assertEquals("N0CALL-10*,WIDE2-1,WIDE1-1",
                DigipeaterService.updatedPath(",WIDE2-2,WIDE1-1", CALL, ALIASES, false));
        assertEquals("PRIOR*,N0CALL-10*",
                DigipeaterService.updatedPath(",PRIOR*,WIDE1-1", CALL, ALIASES, false));
    }

    @Test
    public void rejectsAlreadyRepeatedIndirectAndUnmatchedPackets() {
        assertNull(DigipeaterService.updatedPath(",N0CALL-10*,WIDE2-1", CALL, ALIASES, false));
        assertNull(DigipeaterService.updatedPath(",PRIOR*,WIDE1-1", CALL, ALIASES, true));
        assertNull(DigipeaterService.updatedPath(",OTHER,WIDE1-1", CALL, ALIASES, false));
    }
}
