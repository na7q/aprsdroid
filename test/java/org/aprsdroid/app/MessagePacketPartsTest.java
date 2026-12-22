package org.aprsdroid.app;

import org.junit.Test;

import java.nio.charset.StandardCharsets;
import java.util.List;

import static org.junit.Assert.*;

public class MessagePacketPartsTest {
    @Test
    public void leavesOneFullPacketUnnumbered() {
        String text = String.join("", java.util.Collections.nCopies(67, "x"));
        assertEquals(java.util.Collections.singletonList(text), MessagePacketParts.split(text, 67));
    }

    @Test
    public void prefersWordBoundaries() {
        String first = String.join("", java.util.Collections.nCopies(10, "hello "));
        assertEquals(java.util.Arrays.asList("1/2 " + first, "2/2 everyone"),
                MessagePacketParts.split(first + "everyone", 67));
    }

    @Test
    public void budgetsForTwoDigitNumberingAndMultibyteText() {
        String text = String.join("", java.util.Collections.nCopies(150, "🙂"));
        List<String> parts = MessagePacketParts.split(text, 67);
        assertTrue(parts.size() >= 10);
        StringBuilder joined = new StringBuilder();
        for (int index = 0; index < parts.size(); index++) {
            String part = parts.get(index);
            String prefix = (index + 1) + "/" + parts.size() + " ";
            assertTrue(part.startsWith(prefix));
            assertTrue(part.getBytes(StandardCharsets.UTF_8).length <= 67);
            joined.append(part.substring(prefix.length()));
        }
        assertEquals(text, joined.toString());
    }
    @Test
    public void repeatsSmsNumberOrAliasWithinTheByteLimit() {
        for (String route : new String[]{"@1234567890", "@HOME"}) {
            String draft = route + "  " + String.join("", java.util.Collections.nCopies(150, "é🙂 "));
            List<String> parts = MessagePacketParts.splitFor("sms", draft, 67, true);
            assertTrue(parts.size() >= 10);
            for (int i = 0; i < parts.size(); i++) {
                assertTrue(parts.get(i).startsWith(route + " " + (i + 1) + "/" + parts.size() + " "));
                assertTrue(parts.get(i).getBytes(StandardCharsets.UTF_8).length <= 67);
            }
            assertEquals(draft, MessagePacketParts.joinOutgoing(parts));
        }
    }

    @Test
    public void appliesOnlyToEnabledMultipartSms() {
        String shortDraft = "@HOME Hello";
        assertEquals(java.util.Collections.singletonList(shortDraft),
                MessagePacketParts.splitFor("SMS", shortDraft, 67, true));
        String longDraft = "@HOME " + String.join("", java.util.Collections.nCopies(70, "x"));
        List<String> ordinary = MessagePacketParts.split(longDraft, 67);
        assertEquals(ordinary, MessagePacketParts.splitFor("WX", longDraft, 67, true));
        assertEquals(ordinary, MessagePacketParts.splitFor("SMS", longDraft, 67, false));
        assertEquals(longDraft, MessagePacketParts.joinOutgoing(ordinary));
        assertNull(MessagePacketParts.splitFor("SMS", longDraft.substring(6), 67, true));
        assertNull(MessagePacketParts.splitFor("SMS", "@" + longDraft.substring(6) + " hello", 67, true));
    }
}
