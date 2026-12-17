package org.aprsdroid.app;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

public class MessageBulletinsTest {
    @Test
    public void acceptsNumberedAndGroupBulletins() {
        MessageBulletins bulletins = MessageBulletins.INSTANCE;
        assertTrue(bulletins.isNumbered("BLN0"));
        assertTrue(bulletins.isNumbered("BLN9LOCAL"));
        assertFalse(bulletins.isBulletin("BLN9LOCALS"));
        assertFalse(bulletins.isBulletin("BLN"));
        assertFalse(bulletins.isBulletin("N0CALL"));
    }

    @Test
    public void receivesLetteredAnnouncementsWithoutOfferingThemInComposer() {
        MessageBulletins bulletins = MessageBulletins.INSTANCE;
        assertTrue(bulletins.isBulletin("BLNA"));
        assertFalse(bulletins.isNumbered("BLNA"));
        assertFalse(bulletins.isBulletin("BLNACLUB"));
    }

    @Test
    public void normalizesAnOptionalBulletinDigiPath() {
        MessageBulletins bulletins = MessageBulletins.INSTANCE;
        assertEquals("", bulletins.normalizeDigiPath("  "));
        assertEquals("WIDE1-1,NA7Q-15", bulletins.normalizeDigiPath(" wide1-1, na7q-15 "));
    }

    @Test
    public void rejectsInvalidBulletinDigiPaths() {
        MessageBulletins bulletins = MessageBulletins.INSTANCE;
        assertNull(bulletins.normalizeDigiPath("WIDE1-1*"));
        assertNull(bulletins.normalizeDigiPath("WIDE1-16"));
        assertNull(bulletins.normalizeDigiPath("WIDE1-1,,WIDE2-1"));
        assertNull(bulletins.normalizeDigiPath("A,B,C,D,E,F,G,H,I"));
    }

    @Test
    public void retainsStoredDirectAndGroupKindsFromThePreviousBuild() {
        assertEquals(MessageKind.DIRECT, MessageKind.Companion.fromId(0));
        assertEquals(MessageKind.GROUP, MessageKind.Companion.fromId(1));
        assertEquals(MessageKind.BULLETIN, MessageKind.Companion.fromId(2));
    }
}
