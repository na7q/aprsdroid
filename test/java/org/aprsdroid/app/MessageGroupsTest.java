package org.aprsdroid.app;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class MessageGroupsTest {
    @Test
    public void groupNamesFitTheAprsAddresseeField() {
        MessageGroups groups = MessageGroups.INSTANCE;
        assertEquals("MY-CLUB", groups.normalize("  my-club "));
        assertTrue(groups.isValid("CLUB12345"));
        assertFalse(groups.isValid("CLUB123456"));
        assertFalse(groups.isValid("BLN1CLUB"));
        assertFalse(groups.isValid("A/B"));
    }
}
