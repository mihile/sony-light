package com.sonylight.app

import android.content.Context
import java.util.Locale
import java.util.concurrent.atomic.AtomicReference

/**
 * Shared Korean/English language helper for Android Kotlin components.
 * When preference is "auto", selects Korean if OS language is "ko" or region is "KR",
 * and English everywhere else.
 */
internal object AppLocale {
    private const val PREFS_NAME = "sony_light_prefs"
    private const val KEY_LANGUAGE = "app_language"
    private val cachedPref = AtomicReference<String?>(null)

    fun normalizePref(raw: String?): String = when (raw?.trim()?.lowercase(Locale.ROOT)) {
        "ko", "kr", "korean" -> "ko"
        "en", "english" -> "en"
        else -> "auto"
    }

    fun isKoreanLocale(locale: Locale?): Boolean {
        if (locale == null) return false
        return locale.language.equals("ko", ignoreCase = true) ||
            locale.country.equals("KR", ignoreCase = true)
    }

    fun isSystemKorean(context: Context? = null): Boolean {
        val ctxLocale = runCatching {
            context?.resources?.configuration?.locales?.takeIf { !it.isEmpty }?.get(0)
        }.getOrNull()
        return isKoreanLocale(ctxLocale ?: Locale.getDefault()) || isKoreanLocale(Locale.getDefault())
    }

    fun init(context: Context) {
        val raw = runCatching {
            context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .getString(KEY_LANGUAGE, "auto")
        }.getOrNull()
        cachedPref.set(normalizePref(raw))
    }

    fun getPref(context: Context? = null): String {
        cachedPref.get()?.let { return it }
        if (context != null) init(context)
        return cachedPref.get() ?: "auto"
    }

    fun setPref(context: Context?, raw: String) {
        val norm = normalizePref(raw)
        cachedPref.set(norm)
        if (context != null) {
            runCatching {
                context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                    .edit().putString(KEY_LANGUAGE, norm).apply()
            }
        }
    }

    fun isKorean(context: Context? = null): Boolean = when (getPref(context)) {
        "ko" -> true
        "en" -> false
        else -> isSystemKorean(context)
    }

    fun tr(ko: String, en: String, context: Context? = null): String =
        if (isKorean(context)) ko else en
}
