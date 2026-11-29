package com.kravtsov.kumowatch

import java.net.URLEncoder

data class Diagnostics(val version: String, val os: String, val log: String)

/**
 * A new-issue link and what did not fit in it: [cut] when the description lost its end, [logLines]
 * how many of the log's [logTotal] lines it carries.
 */
data class IssueLink(val url: String, val cut: Boolean, val logLines: Int, val logTotal: Int)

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

    fun url(title: String, description: String, phone: String, computer: String, log: String?): String =
        link(title, description, phone, computer, log).url

    fun link(title: String, description: String, phone: String, computer: String, log: String?): IssueLink {
        val phone = capped(phone, MAX_ENVIRONMENT, 1000)
        val computer = capped(computer, MAX_ENVIRONMENT, 1000)
        // 256 is GitHub's title limit.
        val heading = capped(title.trim(), 256, 2000).ifEmpty { "Problem: " }
        val text = description.trim()
        val lines = log?.lines()?.dropLastWhile { it.isBlank() }.orEmpty()
        val bare = build(heading, text, phone, computer, null)
        if (bare.length <= MAX_URL) {
            if (lines.isEmpty()) return IssueLink(bare, cut = false, logLines = 0, logTotal = 0)
            // The newest lines that fit, by a running budget: each line costs its encoded length
            // plus an encoded newline, so every line is encoded once.
            var used = build(heading, text, phone, computer, lines.takeLast(1)).length
            var from = lines.size
            for (i in lines.indices.reversed()) {
                val cost = if (i == lines.lastIndex) 0 else encode(lines[i]).length + "%0A".length
                if (used + cost > MAX_URL) break
                used += cost
                from = i
            }
            // The summary's line count can add a digit or two.
            while (from < lines.size) {
                val url = build(heading, text, phone, computer, lines.subList(from, lines.size))
                if (url.length <= MAX_URL) return IssueLink(url, cut = false, logLines = lines.size - from, logTotal = lines.size)
                from++
            }
            return IssueLink(bare, cut = false, logLines = 0, logTotal = lines.size)
        }
        var low = 0
        var high = text.length
        while (low < high) {
            val mid = (low + high + 1) / 2
            if (build(heading, text.take(mid) + "…", phone, computer, null).length <= MAX_URL) low = mid else high = mid - 1
        }
        if (low > 0 && text[low - 1].isHighSurrogate()) low--
        return IssueLink(build(heading, text.take(low) + "…", phone, computer, null), cut = true, logLines = 0, logTotal = lines.size)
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
