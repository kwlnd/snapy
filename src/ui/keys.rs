//! Letter shortcuts by the key, not by the layout: under the Russian layout
//! gpui reports «з» for the P key, so shortcuts would only work in English.

/// The Latin letter on the same key of a QWERTY / ЙЦУКЕН keyboard; other
/// keys come back unchanged.
pub fn latin(key: &str) -> &str {
    const PAIRS: [(&str, &str); 33] = [
        ("й", "q"), ("ц", "w"), ("у", "e"), ("к", "r"), ("е", "t"), ("н", "y"), ("г", "u"), ("ш", "i"), ("щ", "o"), ("з", "p"), ("х", "["),
        ("ъ", "]"), ("ф", "a"), ("ы", "s"), ("в", "d"), ("а", "f"), ("п", "g"), ("р", "h"), ("о", "j"), ("л", "k"), ("д", "l"), ("ж", ";"),
        ("э", "'"), ("я", "z"), ("ч", "x"), ("с", "c"), ("м", "v"), ("и", "b"), ("т", "n"), ("ь", "m"), ("б", ","), ("ю", "."), ("ё", "`"),
    ];
    PAIRS.iter().find(|(ru, _)| *ru == key).map_or(key, |(_, en)| en)
}

