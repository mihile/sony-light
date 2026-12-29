package com.sonylight.app

import org.junit.Assert.*
import org.junit.Test
import java.util.Locale

class AppLocaleTest {
    @Test fun koreanLanguageOrKoreaRegionSelectsKorean() {
        assertTrue(AppLocale.isKoreanLocale(Locale.KOREA))
        assertTrue(AppLocale.isKoreanLocale(Locale.KOREAN))
        assertTrue(AppLocale.isKoreanLocale(Locale.forLanguageTag("ko-US")))
        assertTrue(AppLocale.isKoreanLocale(Locale.forLanguageTag("en-KR")))
        assertTrue(AppLocale.isKoreanLocale(Locale.forLanguageTag("ja-KR")))
    }

    @Test fun nonKoreanLocalesSelectEnglish() {
        assertFalse(AppLocale.isKoreanLocale(Locale.US))
        assertFalse(AppLocale.isKoreanLocale(Locale.UK))
        assertFalse(AppLocale.isKoreanLocale(Locale.JAPAN))
        assertFalse(AppLocale.isKoreanLocale(Locale.GERMANY))
        assertFalse(AppLocale.isKoreanLocale(Locale.forLanguageTag("zh-CN")))
        assertFalse(AppLocale.isKoreanLocale(null))
    }

    @Test fun manualPreferenceOverridesAuto() {
        val prev = AppLocale.getPref()
        try {
            AppLocale.setPref(null, "en")
            assertEquals("en", AppLocale.getPref())
            assertFalse(AppLocale.isKorean())
            assertEquals("Hello", AppLocale.tr("안녕", "Hello"))

            AppLocale.setPref(null, "ko")
            assertEquals("ko", AppLocale.getPref())
            assertTrue(AppLocale.isKorean())
            assertEquals("안녕", AppLocale.tr("안녕", "Hello"))

            AppLocale.setPref(null, "invalid")
            assertEquals("auto", AppLocale.getPref())
        } finally {
            AppLocale.setPref(null, prev)
        }
    }
}
