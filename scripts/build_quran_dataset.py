#!/usr/bin/env python3
"""
MicroPDF Local Ampara (Juz 30, Surahs 78-114) Dataset Builder.

Zero external dependencies (Python 3 standard library only).

Modes:
  1. --mode open (default)
     Builds the 100% open/republishable dataset used as MicroPDF's built-in pack:
       - Arabic:       Tanzil Project Uthmani text (CC-BY 3.0, https://tanzil.net)
       - English:      Rowwad Translation Center (english_rwwad, via QuranEnc.com)
       - EN Tafsir:    Abdullah Yusuf Ali 1934-1938 original commentary (Public Domain)
       - Bangla:       Dr. Abu Bakr Muhammad Zakaria (bengali_zakaria, via QuranEnc.com)
       - BN Tafsir:    Dr. Zakaria detailed footnotes + Al-Mukhtasar fallback (QuranEnc.com)

  2. --mode full
     Builds a personal local pack on YOUR machine with Arabic + English + Bangla +
     Tafsir (English & Bangla) fetched directly from Quran.com API v4 for your own
     offline reading inside MicroPDF. Do NOT commit or redistribute the generated
     full pack in public repositories.

  3. Local Tanzil files (--arabic-file / --en-file / --bn-file)
     Builds a pack completely offline from downloaded Tanzil pipe-delimited .txt files
     (format: surah|ayah|text).

Usage examples:
  # Build the open-licensed built-in pack (Arabic + English):
  python3 scripts/build_quran_dataset.py --mode open --out ampara_juz30.bin.z

  # Build a personal local pack with Bangla translation + English & Bangla Tafsir:
  python3 scripts/build_quran_dataset.py --mode full --out ampara_juz30.bin.z

  # Build an uncompressed plain-text pack (also supported by MicroPDF):
  python3 scripts/build_quran_dataset.py --mode full --plain --out ampara_juz30.txt

After building, either:
  - Click "Import Pack..." inside MicroPDF's Ampara Quran tab, OR
  - Place `ampara_juz30.bin.z` (or `ampara_juz30.txt`) next to the MicroPDF executable.
"""

from __future__ import annotations

import argparse
import html
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
import zlib
from typing import Dict, List, Optional, Tuple

USER_AGENT = "MicroPDF-Local-Dataset-Builder/1.0"

TANZIL_UTHMANI_URL = (
    "https://tanzil.net/pub/download/index.php?quranType=uthmani&outType=txt-2&agree=true"
)
TANZIL_PICKTHALL_URL = "https://tanzil.net/trans/en.pickthall"
QURAN_API_V4 = "https://api.quran.com/api/v4"

# Classical Surah metadata for all 114 Surahs of the Noble Quran
ALL_SURAHS: List[Tuple[int, str, str, str, str]] = [
    (1, "الفاتحة", "Al-Fatihah", "The Opener", "Makkah"),
    (2, "البقرة", "Al-Baqarah", "The Cow", "Madinah"),
    (3, "آل عمران", "Ali 'Imran", "Family of Imran", "Madinah"),
    (4, "النساء", "An-Nisa", "The Women", "Madinah"),
    (5, "المائدة", "Al-Ma'idah", "The Table Spread", "Madinah"),
    (6, "الأنعام", "Al-An'am", "The Cattle", "Makkah"),
    (7, "الأعراف", "Al-A'raf", "The Heights", "Makkah"),
    (8, "الأنفال", "Al-Anfal", "The Spoils of War", "Madinah"),
    (9, "التوبة", "At-Tawbah", "The Repentance", "Madinah"),
    (10, "يونس", "Yunus", "Jonah", "Makkah"),
    (11, "هود", "Hud", "Hud", "Makkah"),
    (12, "يوسف", "Yusuf", "Joseph", "Makkah"),
    (13, "الرعد", "Ar-Ra'd", "The Thunder", "Madinah"),
    (14, "إبراهيم", "Ibrahim", "Abraham", "Makkah"),
    (15, "الحجر", "Al-Hijr", "The Rocky Tract", "Makkah"),
    (16, "النحل", "An-Nahl", "The Bee", "Makkah"),
    (17, "الإسراء", "Al-Isra", "The Night Journey", "Makkah"),
    (18, "الكهف", "Al-Kahf", "The Cave", "Makkah"),
    (19, "مريم", "Maryam", "Mary", "Makkah"),
    (20, "طه", "Taha", "Ta-Ha", "Makkah"),
    (21, "الأنبياء", "Al-Anbya", "The Prophets", "Makkah"),
    (22, "الحج", "Al-Hajj", "The Pilgrimage", "Madinah"),
    (23, "المؤمنون", "Al-Mu'minun", "The Believers", "Makkah"),
    (24, "النور", "An-Nur", "The Light", "Madinah"),
    (25, "الفرقان", "Al-Furqan", "The Criterion", "Makkah"),
    (26, "الشعراء", "Ash-Shu'ara", "The Poets", "Makkah"),
    (27, "النمل", "An-Naml", "The Ant", "Makkah"),
    (28, "القصص", "Al-Qasas", "The Stories", "Makkah"),
    (29, "العنكبوت", "Al-'Ankabut", "The Spider", "Makkah"),
    (30, "الروم", "Ar-Rum", "The Romans", "Makkah"),
    (31, "لقمان", "Luqman", "Luqman", "Makkah"),
    (32, "السجدة", "As-Sajdah", "The Prostration", "Makkah"),
    (33, "الأحزاب", "Al-Ahzab", "The Combined Forces", "Madinah"),
    (34, "سبإ", "Saba", "Sheba", "Makkah"),
    (35, "فاطر", "Fatir", "Originator", "Makkah"),
    (36, "يس", "Ya-Sin", "Ya Sin", "Makkah"),
    (37, "الصافات", "As-Saffat", "Those who set the Ranks", "Makkah"),
    (38, "ص", "Sad", "The Letter Sad", "Makkah"),
    (39, "الزمر", "Az-Zumar", "The Troops", "Makkah"),
    (40, "غافر", "Ghafir", "The Forgiver", "Makkah"),
    (41, "فصلت", "Fussilat", "Explained in Detail", "Makkah"),
    (42, "الشورى", "Ash-Shuraa", "The Consultation", "Makkah"),
    (43, "الزخرف", "Az-Zukhruf", "The Ornaments of Gold", "Makkah"),
    (44, "الدخان", "Ad-Dukhan", "The Smoke", "Makkah"),
    (45, "الجاثية", "Al-Jathiyah", "The Crouching", "Makkah"),
    (46, "الأحقاف", "Al-Ahqaf", "The Wind-Curved Sandhills", "Makkah"),
    (47, "محمد", "Muhammad", "Muhammad", "Madinah"),
    (48, "الفتح", "Al-Fath", "The Victory", "Madinah"),
    (49, "الحجرات", "Al-Hujurat", "The Rooms", "Madinah"),
    (50, "ق", "Qaf", "The Letter Qaf", "Makkah"),
    (51, "الذاريات", "Adh-Dhariyat", "The Winnowing Winds", "Makkah"),
    (52, "الطور", "At-Tur", "The Mount", "Makkah"),
    (53, "النجم", "An-Najm", "The Star", "Makkah"),
    (54, "القمر", "Al-Qamar", "The Moon", "Makkah"),
    (55, "الرحمن", "Ar-Rahman", "The Beneficent", "Madinah"),
    (56, "الواقعة", "Al-Waqi'ah", "The Inevitable", "Makkah"),
    (57, "الحديد", "Al-Hadid", "The Iron", "Madinah"),
    (58, "المجادلة", "Al-Mujadila", "The Pleading Woman", "Madinah"),
    (59, "الحشر", "Al-Hashr", "The Exile", "Madinah"),
    (60, "الممتحنة", "Al-Mumtahanah", "She that is to be examined", "Madinah"),
    (61, "الصف", "As-Saf", "The Ranks", "Madinah"),
    (62, "الجمعة", "Al-Jumu'ah", "The Congregation, Friday", "Madinah"),
    (63, "المنافقون", "Al-Munafiqun", "The Hypocrites", "Madinah"),
    (64, "التغابن", "At-Taghabun", "The Mutual Disillusion", "Madinah"),
    (65, "الطلاق", "At-Talaq", "The Divorce", "Madinah"),
    (66, "التحريم", "At-Tahrim", "The Prohibition", "Madinah"),
    (67, "الملك", "Al-Mulk", "The Sovereignty", "Makkah"),
    (68, "القلم", "Al-Qalam", "The Pen", "Makkah"),
    (69, "الحاقة", "Al-Haqqah", "The Reality", "Makkah"),
    (70, "المعارج", "Al-Ma'arij", "The Ascending Stairways", "Makkah"),
    (71, "نوح", "Nuh", "Noah", "Makkah"),
    (72, "الجن", "Al-Jinn", "The Jinn", "Makkah"),
    (73, "المزمل", "Al-Muzzammil", "The Enshrouded One", "Makkah"),
    (74, "المدثر", "Al-Muddaththir", "The Cloaked One", "Makkah"),
    (75, "القيامة", "Al-Qiyamah", "The Resurrection", "Makkah"),
    (76, "الإنسان", "Al-Insan", "The Man", "Madinah"),
    (77, "المرسلات", "Al-Mursalat", "The Emissaries", "Makkah"),
    (78, "النبإ", "An-Naba", "The Tidings", "Makkah"),
    (79, "النازعات", "An-Nazi'at", "Those who drag forth", "Makkah"),
    (80, "عبس", "'Abasa", "He Frowned", "Makkah"),
    (81, "التكوير", "At-Takwir", "The Overthrowing", "Makkah"),
    (82, "الإنفطار", "Al-Infitar", "The Cleaving", "Makkah"),
    (83, "المطففين", "Al-Mutaffifin", "The Defrauding", "Makkah"),
    (84, "الإنشقاق", "Al-Inshiqaq", "The Sundering", "Makkah"),
    (85, "البروج", "Al-Buruj", "The Mansions of the Stars", "Makkah"),
    (86, "الطارق", "At-Tariq", "The Nightcommer", "Makkah"),
    (87, "الأعلى", "Al-A'la", "The Most High", "Makkah"),
    (88, "الغاشية", "Al-Ghashiyah", "The Overwhelming", "Makkah"),
    (89, "الفجر", "Al-Fajr", "The Dawn", "Makkah"),
    (90, "البلد", "Al-Balad", "The City", "Makkah"),
    (91, "الشمس", "Ash-Shams", "The Sun", "Makkah"),
    (92, "الليل", "Al-Layl", "The Night", "Makkah"),
    (93, "الضحى", "Ad-Duhaa", "The Morning Hours", "Makkah"),
    (94, "الشرح", "Ash-Sharh", "The Relief", "Makkah"),
    (95, "التين", "At-Tin", "The Fig", "Makkah"),
    (96, "العلق", "Al-'Alaq", "The Clot", "Makkah"),
    (97, "القدر", "Al-Qadr", "The Power", "Makkah"),
    (98, "البينة", "Al-Bayyinah", "The Clear Proof", "Madinah"),
    (99, "الزلزلة", "Az-Zalzalah", "The Earthquake", "Madinah"),
    (100, "العاديات", "Al-'Adiyat", "The Courser", "Makkah"),
    (101, "القارعة", "Al-Qari'ah", "The Calamity", "Makkah"),
    (102, "التكاثر", "At-Takathur", "The Rivalry in world increase", "Makkah"),
    (103, "العصر", "Al-'Asr", "The Declining Day", "Makkah"),
    (104, "الهمزة", "Al-Humazah", "The Traducer", "Makkah"),
    (105, "الفيل", "Al-Fil", "The Elephant", "Makkah"),
    (106, "قريش", "Quraysh", "Quraysh", "Makkah"),
    (107, "الماعون", "Al-Ma'un", "The Small kindnesses", "Makkah"),
    (108, "الكوثر", "Al-Kawthar", "The Abundance", "Makkah"),
    (109, "الكافرون", "Al-Kafirun", "The Disbelievers", "Makkah"),
    (110, "النصر", "An-Nasr", "The Divine Support", "Madinah"),
    (111, "المسد", "Al-Masad", "The Palm Fiber", "Makkah"),
    (112, "الإخلاص", "Al-Ikhlas", "The Sincerity", "Makkah"),
    (113, "الفلق", "Al-Falaq", "The Daybreak", "Makkah"),
    (114, "الناس", "An-Nas", "Mankind", "Makkah"),
]
AMPARA_SURAHS: List[Tuple[int, str, str, str, str]] = [s for s in ALL_SURAHS if s[0] >= 78]


def esc(text: str) -> str:
    """Escape backslashes, pipes, and newlines for MicroPDF's line-oriented format."""
    cleaned = text.replace("\r\n", "\n").replace("\r", "\n").strip()
    cleaned = cleaned.replace("\n", " ")
    return cleaned.replace("\\", "\\\\").replace("|", "\\p")


def strip_html(raw: str) -> str:
    """Convert HTML tafsir/translation snippets into clean readable text."""
    if not raw:
        return ""
    # Remove footnote superscripts (<sup foot_note=...>1</sup>)
    s = re.sub(r"<sup\b[^>]*>.*?</sup>", "", raw, flags=re.IGNORECASE | re.DOTALL)
    # Turn block boundaries into double-space / paragraph breaks
    s = re.sub(r"</?(p|div|br|h[1-6]|li)\b[^>]*>", "\n", s, flags=re.IGNORECASE)
    s = re.sub(r"<[^>]+>", "", s)
    s = html.unescape(s)
    lines = [re.sub(r"[ \t]+", " ", ln).strip() for ln in s.splitlines()]
    lines = [ln for ln in lines if ln]
    return "  ".join(lines)


def fetch_text(url: str, retries: int = 3) -> str:
    last_err: Optional[Exception] = None
    for attempt in range(1, retries + 1):
        req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                return resp.read().decode("utf-8-sig")
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            last_err = exc
            if attempt < retries:
                time.sleep(1.0 * attempt)
    raise RuntimeError(f"Failed to fetch {url}: {last_err}")


def fetch_json(url: str) -> dict:
    return json.loads(fetch_text(url))


def parse_tanzil_txt(
    raw: str, min_surah: int = 78, max_surah: int = 114
) -> Tuple[Dict[Tuple[int, int], str], List[str]]:
    """Parse Tanzil pipe-delimited `surah|ayah|text` files and preserve `#` header comments."""
    verses: Dict[Tuple[int, int], str] = {}
    comments: List[str] = []
    for line in raw.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        if stripped.startswith("#"):
            comments.append(stripped)
            continue
        parts = stripped.split("|", 2)
        if len(parts) != 3:
            continue
        try:
            s_num = int(parts[0])
            a_num = int(parts[1])
        except ValueError:
            continue
        if min_surah <= s_num <= max_surah:
            verses[(s_num, a_num)] = parts[2].strip()
    return verses, comments


QURANENC_API = "https://quranenc.com/api/v1"
YUSUF_ALI_1938_URL = "https://www.alim.org/translation/yusuf-ali/{surah}/"


def fetch_quranenc_surah(key: str, surah_num: int) -> Dict[int, Tuple[str, str]]:
    """Fetch `(translation, footnotes)` per ayah from QuranEnc API v1 (verbatim)."""
    url = f"{QURANENC_API}/translation/sura/{key}/{surah_num}"
    data = fetch_json(url)
    out: Dict[int, Tuple[str, str]] = {}
    for entry in data.get("result", []):
        try:
            a_num = int(entry.get("aya", 0))
        except (TypeError, ValueError):
            continue
        if a_num <= 0:
            continue
        tr = (entry.get("translation") or "").strip()
        fn = (entry.get("footnotes") or "").strip()
        out[a_num] = (tr, fn)
    return out


def fetch_yusuf_ali_1938_notes(surah_num: int) -> Dict[int, str]:
    """Fetch Abdullah Yusuf Ali's original 1934-1938 Public Domain commentary footnotes per ayah."""
    url = YUSUF_ALI_1938_URL.format(surah=surah_num)
    text = fetch_text(url)
    parts = re.split(r'<div id="yatTranslation(\d+)">', text)
    ayah_notes: Dict[int, str] = {}
    for i in range(1, len(parts), 2):
        try:
            a_num = int(parts[i])
        except ValueError:
            continue
        chunk = parts[i + 1]
        end = chunk.find('<div id="translation')
        if end != -1:
            chunk = chunk[:end]
        notes = re.findall(r'<p id="yatFNote(\d+)"[^>]*>(.*?)</p>', chunk, re.DOTALL)
        cleaned: List[str] = []
        for fn_id, body in notes:
            b = strip_html(body)
            if b:
                cleaned.append(f"[Note {fn_id}] {b}")
        if cleaned:
            ayah_notes[a_num] = "  ".join(cleaned)
    return ayah_notes


def fetch_quranenc_version(lang: str, key: str, fallback: str) -> str:
    try:
        data = fetch_json(f"{QURANENC_API}/translations/list/{lang}")
        for t in data.get("translations", []):
            if t.get("key") == key and t.get("version"):
                return str(t["version"])
    except Exception:
        pass
    return fallback


def build_open_mode(
    arabic_file: Optional[str],
    en_file: Optional[str],
    bn_file: Optional[str],
    all_surahs: bool = False,
) -> str:
    surah_list = ALL_SURAHS if all_surahs else AMPARA_SURAHS
    min_s = 1 if all_surahs else 78
    scope_label = "Full 114-Surah Quran" if all_surahs else "Ampara (Juz 30)"
    print(
        f"Building {scope_label} dataset "
        "(Tanzil Uthmani + Rowwad EN + Yusuf Ali 1938 EN Tafsir + Dr. Zakaria BN & Tafsir)..."
    )
    if arabic_file:
        ar_raw = open(arabic_file, "r", encoding="utf-8-sig").read()
    else:
        print(f"  Fetching Arabic Uthmani from {TANZIL_UTHMANI_URL} ...")
        ar_raw = fetch_text(TANZIL_UTHMANI_URL)
    ar_map, ar_comments = parse_tanzil_txt(ar_raw, min_surah=min_s, max_surah=114)

    en_ver = fetch_quranenc_version("en", "english_rwwad", "1.0.21")
    en_file_map: Dict[Tuple[int, int], str] = {}
    if en_file:
        en_file_map, _ = parse_tanzil_txt(open(en_file, "r", encoding="utf-8-sig").read(), min_surah=min_s, max_surah=114)

    bn_file_map: Dict[Tuple[int, int], str] = {}
    if bn_file:
        bn_file_map, _ = parse_tanzil_txt(open(bn_file, "r", encoding="utf-8-sig").read(), min_surah=min_s, max_surah=114)

    out_lines: List[str] = [
        f"# MicroPDF {scope_label} Open-Licensed Dataset",
        "# Arabic: Tanzil Quran Text (Uthmani), Copyright (C) 2007-2026 Tanzil Project",
        "#   License: Creative Commons Attribution 3.0 (https://tanzil.net)",
        "#   Verbatim copy; changing the Quran text is not allowed.",
        f"# English Translation: Rowwad Translation Center (english_rwwad, v{en_ver})",
        "#   Source: Encyclopedia of the Noble Quran (https://quranenc.com)",
        "#   Redistributed verbatim per QuranEnc.com Terms of Use.",
        "# English Commentary: Abdullah Yusuf Ali (Original 1934-1938 Edition, Public Domain)",
        "#   Detailed verse commentary footnotes covering historical context and linguistics.",
        "# Bangla Translation & Detailed Tafsir: Dr. Abu Bakr Muhammad Zakaria (bengali_zakaria)",
        "#   Source: Encyclopedia of the Noble Quran (https://quranenc.com)",
        "#   Redistributed verbatim per QuranEnc.com Terms of Use.",
        "# Bangla Concise Tafsir Fallback: Al-Mukhtasar fi Tafsir al-Qur'an al-Karim (bengali_mokhtasar)",
        "#   Source: Encyclopedia of the Noble Quran (https://quranenc.com)",
        "#   Redistributed verbatim per QuranEnc.com Terms of Use.",
    ]
    for c in ar_comments:
        out_lines.append(c)

    total_ayahs = 0
    en_tafsir_ayahs = 0
    bn_zakaria_ayahs = 0
    for s_num, name_ar, name_en, meaning_en, rev in surah_list:
        print(f"  [{s_num}/114] Surah {name_en} ...", flush=True)
        en_qe = {} if en_file else fetch_quranenc_surah("english_rwwad", s_num)
        bn_qe = {} if bn_file else fetch_quranenc_surah("bengali_zakaria", s_num)
        bt_qe = fetch_quranenc_surah("bengali_mokhtasar", s_num)
        ya_notes = fetch_yusuf_ali_1938_notes(s_num)

        out_lines.append(
            f"S|{s_num}|{esc(name_ar)}|{esc(name_en)}|{esc(meaning_en)}|{esc(rev)}"
        )
        ayah_nums = sorted(a for (s, a) in ar_map.keys() if s == s_num)
        for a_num in ayah_nums:
            ar = ar_map[(s_num, a_num)]
            if en_file:
                en, en_rwwad_note = en_file_map.get((s_num, a_num), ""), ""
            else:
                en, en_rwwad_note = en_qe.get(a_num, ("", ""))
            en_tafsir = ya_notes.get(a_num, "") or strip_html(en_rwwad_note)
            if en_tafsir:
                en_tafsir_ayahs += 1

            if bn_file:
                bn, bn_zakaria_fn = bn_file_map.get((s_num, a_num), ""), ""
            else:
                bn, bn_zakaria_fn = bn_qe.get(a_num, ("", ""))
            bn_zakaria_clean = strip_html(bn_zakaria_fn)
            if bn_zakaria_clean:
                bn_tafsir = bn_zakaria_clean
                bn_zakaria_ayahs += 1
            else:
                bn_tafsir = strip_html(bt_qe.get(a_num, ("", ""))[0])

            out_lines.append(
                f"A|{a_num}|{esc(ar)}|{esc(en)}|{esc(en_tafsir)}|{esc(bn)}|{esc(bn_tafsir)}"
            )
            total_ayahs += 1

    print(
        f"  Assembled {len(surah_list)} surahs, {total_ayahs} ayahs "
        f"(EN commentary: {en_tafsir_ayahs}/{total_ayahs}, "
        f"BN Zakaria detailed tafsir: {bn_zakaria_ayahs}/{total_ayahs} + Al-Mukhtasar fallback)."
    )
    return "\n".join(out_lines) + "\n"


def fetch_quran_v4_tafsir_for_surah(tafsir_id: int, surah_num: int) -> Dict[int, str]:
    """Fetch tafsir entries for a surah from Quran.com API v4, deduplicating grouped ayahs."""
    by_ayah: Dict[int, str] = {}
    seen_texts: set[str] = set()
    page = 1
    while True:
        url = f"{QURAN_API_V4}/tafsirs/{tafsir_id}/by_chapter/{surah_num}?per_page=50&page={page}"
        data = fetch_json(url)
        entries = data.get("tafsirs", [])
        for entry in entries:
            vkey = entry.get("verse_key", "")
            text = strip_html(entry.get("text", ""))
            if not text or ":" not in vkey:
                continue
            try:
                a_num = int(vkey.split(":")[1])
            except ValueError:
                continue
            # Ibn Kathir often repeats the exact same commentary for consecutive ayahs;
            # MicroPDF groups consecutive ayahs automatically under the first ayah.
            if text in seen_texts:
                continue
            seen_texts.add(text)
            by_ayah[a_num] = text
        pagination = data.get("pagination") or {}
        next_page = pagination.get("next_page")
        if not next_page:
            break
        page = int(next_page)
    return by_ayah


def build_full_mode(
    en_trans_id: int,
    bn_trans_id: int,
    en_tafsir_id: int,
    bn_tafsir_id: int,
    fallback_en_tafsir_id: int,
    all_surahs: bool = False,
) -> str:
    surah_list = ALL_SURAHS if all_surahs else AMPARA_SURAHS
    scope_label = "Full 114-Surah Quran" if all_surahs else "Ampara (Juz 30)"
    print(f"Building personal local {scope_label} pack (Arabic + EN + BN + Tafsir)...")
    print("NOTE: This pack is for your personal offline reading inside MicroPDF.")
    print("      Do not commit or redistribute third-party translations/tafsirs publicly.")

    out_lines: List[str] = [
        f"# MicroPDF Personal Local {scope_label} Dataset",
        f"# Built locally via scripts/build_quran_dataset.py (en_trans={en_trans_id}, bn_trans={bn_trans_id}, en_tafsir={en_tafsir_id}, bn_tafsir={bn_tafsir_id})",
    ]
    total_ayahs = 0

    for s_num, name_ar, name_en, meaning_en, rev in surah_list:
        print(f"  [{s_num}/114] Surah {name_en} ...", flush=True)
        out_lines.append(
            f"S|{s_num}|{esc(name_ar)}|{esc(name_en)}|{esc(meaning_en)}|{esc(rev)}"
        )

        # Fetch verses (Uthmani Arabic + EN & BN translations)
        verses_by_num: Dict[int, Tuple[str, str, str]] = {}
        page = 1
        while True:
            url = (
                f"{QURAN_API_V4}/verses/by_chapter/{s_num}"
                f"?language=en&fields=text_uthmani"
                f"&translations={en_trans_id},{bn_trans_id}"
                f"&per_page=50&page={page}"
            )
            data = fetch_json(url)
            for v in data.get("verses", []):
                a_num = int(v.get("verse_number", 0))
                ar = (v.get("text_uthmani") or "").strip()
                en_t = ""
                bn_t = ""
                for tr in v.get("translations", []):
                    rid = tr.get("resource_id")
                    txt = strip_html(tr.get("text", ""))
                    if rid == en_trans_id:
                        en_t = txt
                    elif rid == bn_trans_id:
                        bn_t = txt
                verses_by_num[a_num] = (ar, en_t, bn_t)
            next_page = (data.get("pagination") or {}).get("next_page")
            if not next_page:
                break
            page = int(next_page)

        en_tafsir = fetch_quran_v4_tafsir_for_surah(en_tafsir_id, s_num)
        if not en_tafsir and fallback_en_tafsir_id:
            en_tafsir = fetch_quran_v4_tafsir_for_surah(fallback_en_tafsir_id, s_num)
        bn_tafsir = fetch_quran_v4_tafsir_for_surah(bn_tafsir_id, s_num)

        for a_num in sorted(verses_by_num.keys()):
            ar, en_t, bn_t = verses_by_num[a_num]
            et = en_tafsir.get(a_num, "")
            bt = bn_tafsir.get(a_num, "")
            out_lines.append(
                f"A|{a_num}|{esc(ar)}|{esc(en_t)}|{esc(et)}|{esc(bn_t)}|{esc(bt)}"
            )
            total_ayahs += 1

    print(f"  Assembled {len(surah_list)} surahs, {total_ayahs} ayahs.")
    return "\n".join(out_lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Build an offline Quran dataset (Juz 30 or all 114 Surahs) for MicroPDF."
    )
    parser.add_argument(
        "--mode",
        choices=("open", "full"),
        default="open",
        help="'open' (default) = Tanzil Uthmani + Rowwad EN + Yusuf Ali EN Tafsir + Dr. Zakaria BN & Tafsir; "
        "'full' = Quran.com API v4 custom translation/tafsir IDs.",
    )
    parser.add_argument(
        "--all-surahs",
        action="store_true",
        help="Build all 114 Surahs (1..114) instead of only Juz 30 (78..114).",
    )
    parser.add_argument(
        "--out",
        default="ampara_juz30.bin.z",
        help="Output file path (default: ampara_juz30.bin.z).",
    )
    parser.add_argument(
        "--plain",
        action="store_true",
        help="Write uncompressed UTF-8 text instead of zlib-compressed .bin.z.",
    )
    parser.add_argument("--arabic-file", help="Local Tanzil Arabic .txt file (open mode).")
    parser.add_argument("--en-file", help="Local Tanzil English .txt file (open mode).")
    parser.add_argument("--bn-file", help="Local Tanzil Bangla .txt file (open mode).")
    parser.add_argument("--en-trans", type=int, default=20, help="Quran.com EN translation ID (full mode, default 20 = Saheeh International).")
    parser.add_argument("--bn-trans", type=int, default=161, help="Quran.com BN translation ID (full mode, default 161 = Taisirul Quran).")
    parser.add_argument("--en-tafsir", type=int, default=169, help="Quran.com EN tafsir ID (full mode, default 169 = Ibn Kathir).")
    parser.add_argument("--bn-tafsir", type=int, default=164, help="Quran.com BN tafsir ID (full mode, default 164 = Ibn Kathir BN).")
    parser.add_argument("--fallback-en-tafsir", type=int, default=168, help="Fallback EN tafsir ID if a surah is missing (default 168 = Ma'arif al-Qur'an).")
    args = parser.parse_args()

    if args.mode == "open":
        payload_str = build_open_mode(
            args.arabic_file,
            args.en_file,
            args.bn_file,
            all_surahs=args.all_surahs,
        )
    else:
        payload_str = build_full_mode(
            args.en_trans,
            args.bn_trans,
            args.en_tafsir,
            args.bn_tafsir,
            args.fallback_en_tafsir,
            all_surahs=args.all_surahs,
        )

    raw_bytes = payload_str.encode("utf-8")
    out_bytes = raw_bytes if args.plain else zlib.compress(raw_bytes, level=9)

    out_dir = os.path.dirname(os.path.abspath(args.out))
    if out_dir:
        os.makedirs(out_dir, exist_ok=True)
    with open(args.out, "wb") as f:
        f.write(out_bytes)

    print(f"Saved {args.out} ({len(out_bytes):,} bytes).")
    print("Next step: Open MicroPDF -> Ampara Quran tab -> click 'Import Pack...'")
    print("           or copy this file next to the MicroPDF executable.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
