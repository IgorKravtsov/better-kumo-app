package com.kravtsov.kumowatch

import java.net.URLEncoder

data class Diagnostics(val version: String, val os: String, val log: String)

object IssueReport {
    const val NEW_ISSUE = "https://github.com/IgorKravtsov/better-kumo-app/issues/new"
    const val MAX_URL = 7000

    /**
     * Title and environment lines are capped by characters and by their encoded length (a CJK
     * character takes 9), so together they can never fill the link: 2000 + 2 × 1000 + the template.
     */
    private const val MAX_ENVIRONMENT = 300

    /** At most [chars] UTF-16 units and [encoded] URL characters, never splitting a surrogate pair. */
    internal fun capped(text: String, chars: Int, encoded: Int): String {
        var n = minOf(chars, text.length)
        while (true) {
            if (n in 1 until text.length && text[n - 1].isHighSurrogate()) n--
            if (n == 0 || encode(text.take(n)).length <= encoded) return text.take(n)
            n--
        }
    }

    fun url(title: String, description: String, phone: String, computer: String, log: String?): String {
        val phone = capped(phone, MAX_ENVIRONMENT, 1000)
        val computer = capped(computer, MAX_ENVIRONMENT, 1000)
        // 256 is GitHub's title limit.
        val heading = capped(title.trim(), 256, 2000).ifEmpty { "Problem: " }
        val text = description.trim()
        var lines = log?.lines()?.dropLastWhile { it.isBlank() }.orEmpty()
        // Too long without any log: no line can fit, so skip trying each one.
        if (build(heading, text, phone, computer, null).length > MAX_URL) lines = emptyList()
        while (lines.isNotEmpty()) {
            val url = build(heading, text, phone, computer, lines)
            if (url.length <= MAX_URL) return url
            lines = lines.drop(1)
        }
        if (build(heading, text, phone, computer, null).length <= MAX_URL) {
            return build(heading, text, phone, computer, null)
        }
        var low = 0
        var high = text.length
        while (low < high) {
            val mid = (low + high + 1) / 2
            if (build(heading, text.take(mid) + "…", phone, computer, null).length <= MAX_URL) low = mid else high = mid - 1
        }
        if (low > 0 && text[low - 1].isHighSurrogate()) low--
        return build(heading, text.take(low) + "…", phone, computer, null)
    }

    private fun build(title: String, description: String, phone: String, computer: String, lines: List<String>?): String {
        val body = buildString {
            append("**What happened**\n")
            if (description.isNotEmpty()) append(description).append("\n")
            append("<!-- Add screenshots here: tap \"Paste, drop, or click to add files\" below. -->\n\n")
            append("**Environment**\n- Phone: $phone\n- Computer: $computer\n")
            if (lines != null) {
                append("\n<details><summary>Computer log (last ${lines.size} lines, redacted, check before submitting)</summary>\n\n")
                append("```text\n").append(lines.joinToString("\n")).append("\n```\n</details>\n")
            }
        }
        return "$NEW_ISSUE?title=${encode(title)}&body=${encode(body)}"
    }

    private fun encode(value: String): String = URLEncoder.encode(value, "UTF-8").replace("+", "%20")
}
