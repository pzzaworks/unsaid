//! Finds what was said about the same thing before, by the rare words two texts share.

use std::collections::{BTreeMap, BTreeSet};

/// How words for the same thing begin. Many people talk to their agent in one
/// language and name things in the code in another.
const SAME: &[&[&str]] = &[
    &["passw", "sifre", "parola", "kennwo", "contrase"],
    &["session", "oturum", "sitzung", "sesion"],
    &["phone", "telefon", "telefo", "teleph"],
    &["order", "sipari", "bestell", "pedido", "commande"],
    &["price", "cost", "fiyat", "ucret", "preis", "precio", "prix", "tarif"],
    &["date", "tarih", "datum", "fecha"],
    &["error", "hata", "fehler", "erreur"],
    &["file", "dosya", "datei", "archiv", "fichier"],
    &["picture", "image", "photo", "resim", "gorsel", "foto", "bild", "imagen"],
    &["upload", "yukle", "hochl", "subir", "telech"],
    &["page", "sayfa", "seite", "pagina"],
    &["mail", "email", "eposta", "correo", "courri"],
    &["tax", "vat", "vergi", "kdv", "steuer", "mwst", "impuest", "iva", "tva"],
    &["invoice", "fatura", "rechnung", "factur"],
    &["shipping", "shipment", "deliver", "kargo", "teslim", "gonder", "liefer", "versand", "envio", "livrai"],
    &["pay", "odeme", "zahl", "bezahl", "pago", "paiem"],
    &["customer", "client", "musteri", "kunde"],
    &["refund", "return", "iade", "ruckga", "erstatt", "reembol", "devoluc", "rembour"],
    &["discount", "coupon", "indirim", "kupon", "rabatt", "gutschein", "descuent", "cupon", "remise"],
    &["database", "veritaban", "datenbank"],
    &["colour", "color", "renk", "farbe", "couleur"],
    &["button", "buton", "dugme", "knopf", "boton", "bouton"],
    &["table", "tablo", "tabelle", "tabla"],
    &["search", "arama", "suche", "buscar", "busqued", "recherch"],
    &["address", "adres", "direcc"],
    &["currency", "money", "para", "wahrung", "moneda", "devise"],
    &["limit", "sinir", "grenze", "limite"],
    &["report", "rapor", "bericht", "informe", "rapport"],
    &["notif", "bildirim", "benachr"],
    &["booking", "reserv", "rezerv", "buchung", "randevu", "appoint", "termin", "cita"],
    &["language", "translat", "dil", "ceviri", "sprache", "idioma", "langue"],
    &["account", "hesap", "konto", "cuenta", "compte"],
    &["name", "isim", "nombre", "nom"],
    &["delete", "remove", "silme", "silin", "losch", "borrar", "elimin", "supprim"],
    &["branch", "dal"],
    &["comment", "yorum", "kommentar", "comentar"],
];

/// What stands in every sentence of a language, as `stems` has it. In a short
/// past such a word is as rare as one that says what a text is about.
pub const EMPTY: &[&str] = &[
    "the", "and", "let", "now", "way", "for", "that", "thi", "with", "our", "you", "your", "how", "out", "are", "was", "who", "pleas", "build", "add", "make", "write", "time", "thing", "like", "want", "need", "can", "could", "have", "has", "not", "but", "all", "one", "from", "into", "when", "what", "which", "will", "would", "shoul", "about", "again", "there", "then", "than", "them", "they", "their", "were", "been", "also", "just", "only", "some", "any", "more", "here", "where", "why", "its", "doe", "did", "done", "use", "used", "get", "got", "new", "two", "too", "very", "okay", "yes",
    "bir", "icin", "ile", "ama", "ben", "sen", "biz", "siz", "var", "yok", "daha", "cok", "gibi", "kadar", "sonra", "once", "simdi", "olsun", "olan", "oldu", "olur", "olara", "bunu", "buna", "bunun", "sunu", "onu", "ona", "onun", "hem", "hep", "her", "sey", "seyi", "nasil", "neden", "nerde", "nered", "diye", "bana", "sana", "bize", "lazim", "tamam", "ekle", "ekler", "yap", "yapma", "yapal", "yapti", "yaz", "yazal", "koy", "lutfe", "bak", "bakal", "gore", "iste", "artik", "zaten", "hala", "bile", "veya", "yani", "boyle", "soyle", "hangi",
    "der", "die", "das", "den", "dem", "des", "ein", "eine", "einen", "einem", "einer", "und", "oder", "aber", "mit", "von", "fur", "auf", "aus", "bei", "nach", "uber", "unter", "ist", "sind", "war", "wird", "werde", "wurde", "kann", "konne", "soll", "solle", "muss", "haben", "hat", "habe", "ich", "wir", "ihr", "sie", "uns", "nicht", "kein", "keine", "auch", "noch", "nur", "schon", "jetzt", "dann", "wenn", "weil", "dass", "wie", "wer", "hier", "dort", "bitte", "mach", "mache", "man", "mal", "immer", "alle", "zum", "zur", "sich", "mehr", "doch", "neue", "neuen",
    "los", "las", "una", "uno", "con", "por", "para", "que", "del", "como", "pero", "mas", "esta", "este", "esto", "estan", "son", "era", "fue", "hay", "muy", "sin", "sobre", "todo", "ahora", "hoy", "cuand", "donde", "quien", "tambi", "porqu", "nos", "les", "sus", "pon", "haz", "hacer", "quier", "puede", "tiene", "solo", "cada", "otra", "otro",
    "une", "est", "sont", "dan", "pour", "avec", "sur", "pas", "plu", "qui", "quoi", "mai", "donc", "car", "nou", "vou", "ils", "elle", "ses", "leur", "aux", "tout", "tou", "cette", "ces", "fait", "faire", "faut", "peux", "peut", "met", "ajout", "comme", "quand", "aussi", "bien", "encor",
    "uma", "com", "nao", "sao", "isso", "isto", "ele", "ela", "seu", "sua", "dos", "aos", "foi", "tem", "tudo", "onde", "tambe", "fazer", "faz", "quero", "pode",
    "gli", "per", "che", "non", "piu", "sono", "come", "dove", "anche", "quest", "della", "delle", "dei", "degli", "nel", "nella", "fai", "fare", "vogli", "puoi", "tutto", "tutti",
    "het", "een", "van", "voor", "niet", "ook", "maar", "naar", "aan", "bij", "zijn", "wordt", "worde", "kan", "moet", "hebbe", "heeft", "wij", "jij", "deze", "dit", "als", "wat", "hoe", "nog", "wel", "geen",
];

/// A small letter without its mark: many people type `arsiv` for `arşiv` and `uber` for `über`.
pub fn plain(sign: char) -> Option<char> {
    Some(match sign {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ą' | 'ă' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ı' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ő' => 'o',
        'ř' => 'r',
        'ß' | 'ś' | 'ş' | 'š' | 'ș' => 's',
        'ț' | 'ť' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        // What stands alone after a letter, as the small form of `İ` has it.
        '\u{300}'..='\u{36f}' => return None,
        _ => sign,
    })
}

/// The words of a text by which another one about the same thing is found:
/// `resetLinkExpired` holds three, and `passwords` is `password`.
pub fn stems(text: &str) -> BTreeSet<String> {
    // Long enough to tell `price` from `print`, short enough for `kapanıyor` and `kapansın`.
    const LONG: usize = 5;
    let mut words = vec![String::new()];
    let mut small = false;
    for sign in text.chars().filter(|sign| !('\u{300}'..='\u{36f}').contains(sign)) {
        if !sign.is_alphanumeric() || sign.is_uppercase() && small {
            words.push(String::new());
        }
        small = sign.is_lowercase();
        if sign.is_alphanumeric() && let Some(word) = words.last_mut() {
            word.extend(sign.to_lowercase().filter_map(plain));
        }
    }
    let stem = |word: String| {
        let word = word.strip_suffix('s').filter(|rest| rest.chars().count() > 2 && !rest.ends_with('s')).unwrap_or(&word);
        word.chars().take(LONG).collect::<String>()
    };
    // A short word stands for a thing only when it is all of it: `ivan` is no tax.
    let same = |word: &str| SAME.iter().find(|group| group.iter().any(|start| word == *start || start.chars().count() > 3 && word.starts_with(start))).map(|group| format!("={}", group[0]));
    let words = words.into_iter().filter(|word| word.chars().count() > 2 && !word.chars().all(|c| c.is_ascii_digit()));
    words.map(|word| same(&word).unwrap_or_else(|| stem(word))).collect()
}

/// What a user asks for, set against everything that was said before.
pub struct Request {
    words: BTreeMap<String, f64>,
}

impl Request {
    /// `before` are the stems of each earlier text. A request of two words, such
    /// as "ok, go on", is about whatever came before it, so there is none for it.
    pub fn new(asked: &str, before: Vec<BTreeSet<&String>>) -> Option<Self> {
        let asked = stems(asked);
        if asked.len() < 3 {
            return None;
        }
        let of = |word: &String| before.iter().filter(|words| words.contains(word)).count();
        // A word of every third text says what the project is about. A rarer one still tells two of them apart.
        let common = (before.len() / 3).max(6);
        let value = |count: usize| (before.len() as f64 / count as f64).ln();
        let words = asked.into_iter().filter(|word| !EMPTY.contains(&word.as_str())).map(|word| (of(&word), word)).filter(|(count, _)| (1..=common).contains(count)).map(|(count, word)| (word, value(count)));
        Some(Self { words: words.collect() })
    }

    /// How much a text has to do with the request: more for a rarer word, and 0 for none.
    pub fn shares(&self, words: &BTreeSet<String>) -> f64 {
        self.words.iter().filter(|(word, _)| words.contains(*word)).map(|(_, value)| value).sum()
    }
}

/// Whether a session's log holds a text. There it stands as JSON writes it.
pub fn heard(log: &str, text: &str) -> bool {
    serde_json::to_string(text).is_ok_and(|quoted| log.contains(&quoted[1..quoted.len() - 1]))
}

/// What a session has heard so far. OpenCode hands it over with a request, others name their log.
pub fn log(payload: &serde_json::Value) -> String {
    let own = payload["heard"].as_str().map(str::to_owned);
    own.or_else(|| std::fs::read_to_string(payload["transcript_path"].as_str()?).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_by_their_beginning() {
        assert_eq!(stems("resetLinkExpired, the passwords!"), ["=passw", "expir", "link", "reset", "the"].map(String::from).into());
        assert!(stems("Şifreler").contains("=passw") && !stems("ivan").contains("=tax"));
        assert_eq!(stems("Arşiv menüsü İÇİN"), stems("arsiv menusu icin"));
        assert_eq!(stems("arşiv"), stems("ars\u{327}iv"), "a mark may stand behind its letter");
    }

    #[test]
    fn a_rare_word_says_more_than_a_common_one() {
        let before: Vec<BTreeSet<String>> = (0..40).map(|n| stems(&format!("the cart shows row{n} {}", if n < 3 { "coupon" } else { "" }))).collect();
        let request = Request::new("Show the coupon in the cart of row7", before.iter().map(|words| words.iter().collect()).collect()).unwrap();
        assert!(request.shares(&before[7]) > request.shares(&before[1]) && request.shares(&before[1]) > 0.0);
        assert_eq!(request.shares(&before[9]), 0.0, "every text is about the cart");
        assert!(Request::new("ok, go on", Vec::new()).is_none());
    }

    #[test]
    fn a_text_is_found_in_a_log_as_json_writes_it() {
        let log = serde_json::json!({ "text": "- 2026-12-01: … Call it \"a\", never \"b\"." }).to_string();
        assert!(heard(&log, "Call it \"a\", never \"b\".") && !heard(&log, "Call it \"b\"."));
    }
}
