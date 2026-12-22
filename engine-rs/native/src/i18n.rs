//! The interface's own words in the system language. Apple's content (titles, shelves, categories) arrives already
//! translated through the `l=` request parameter; this covers the text the app draws itself. A language or a string
//! that has no entry is shown in English.

/// The languages with a column in `TABLE`, in column order.
const LANGS: [&str; 10] = ["es", "fr", "de", "it", "pt", "ja", "ko", "zh", "hi", "ru"];

#[rustfmt::skip]
const TABLE: &[(&str, [&str; 10])] = &[
    //                es             fr               de              it              pt              ja            ko         zh        hi            ru
    ("Search",        ["Buscar",      "Recherche",     "Suchen",       "Cerca",        "Buscar",       "検索",        "검색",     "搜索",    "खोजें",       "Поиск"]),
    ("Search...",     ["Buscar...",   "Rechercher...", "Suchen...",    "Cerca...",     "Buscar...",    "検索...",     "검색...",  "搜索...", "खोजें...",    "Поиск..."]),
    ("Home",          ["Inicio",      "Accueil",       "Start",        "Home",         "Início",       "ホーム",      "홈",       "主页",    "होम",         "Главная"]),
    ("New",           ["Novedades",   "Nouveautés",    "Neu",          "Novità",       "Novidades",    "新着",        "새로운 음악", "新内容", "नया",         "Новое"]),
    ("Radio",         ["Radio",       "Radio",         "Radio",        "Radio",        "Rádio",        "ラジオ",      "라디오",   "电台",    "रेडियो",      "Радио"]),
    ("Library",       ["Biblioteca",  "Bibliothèque",  "Mediathek",    "Libreria",     "Biblioteca",   "ライブラリ",  "보관함",   "资料库",  "लाइब्रेरी",   "Медиатека"]),
    ("Recently Added",["Añadido recientemente","Ajouts récents","Zuletzt hinzugefügt","Aggiunti di recente","Adicionado recentemente","最近追加した項目","최근 추가된 항목","最近添加","हाल ही में जोड़े गए","Недавно добавленные"]),
    ("Songs",         ["Canciones",   "Titres",        "Songs",        "Brani",        "Músicas",      "曲",          "노래",     "歌曲",    "गाने",        "Песни"]),
    ("Artists",       ["Artistas",    "Artistes",      "Künstler",     "Artisti",      "Artistas",     "アーティスト","아티스트", "艺人",    "कलाकार",      "Исполнители"]),
    ("Albums",        ["Álbumes",     "Albums",        "Alben",        "Album",        "Álbuns",       "アルバム",    "앨범",     "专辑",    "एल्बम",       "Альбомы"]),
    ("Videos",        ["Vídeos",      "Vidéos",        "Videos",       "Video",        "Vídeos",       "ビデオ",      "비디오",   "视频",    "वीडियो",      "Видео"]),
    ("Playlists",     ["Listas",      "Playlists",     "Playlists",    "Playlist",     "Playlists",    "プレイリスト","플레이리스트","播放列表","प्लेलिस्ट",  "Плейлисты"]),
    ("All Playlists", ["Todas las listas","Toutes les playlists","Alle Playlists","Tutte le playlist","Todas as playlists","すべてのプレイリスト","모든 플레이리스트","所有播放列表","सभी प्लेलिस्ट","Все плейлисты"]),
    ("Edit",          ["Editar",      "Modifier",      "Bearbeiten",   "Modifica",     "Editar",       "編集",        "편집",     "编辑",    "संपादित करें","Править"]),
    ("Apple Music",   ["Apple Music", "Apple Music",   "Apple Music",  "Apple Music",  "Apple Music",  "Apple Music", "Apple Music","Apple Music","Apple Music","Apple Music"]),
    ("Your Library",  ["Tu biblioteca","Ta bibliothèque","Deine Mediathek","La tua libreria","Sua biblioteca","ライブラリ","내 보관함","你的资料库","आपकी लाइब्रेरी","Ваша медиатека"]),
    ("Browse Categories",["Explorar categorías","Parcourir les catégories","Kategorien durchsuchen","Sfoglia le categorie","Explorar categorias","カテゴリを見る","카테고리 둘러보기","浏览分类","श्रेणियां देखें","Категории"]),
    ("Recently Searched",["Búsquedas recientes","Recherches récentes","Zuletzt gesucht","Ricerche recenti","Pesquisas recentes","最近の検索","최근 검색","最近搜索","हाल की खोजें","Недавние запросы"]),
    ("Clear",         ["Borrar",      "Effacer",       "Löschen",      "Cancella",     "Limpar",       "消去",        "지우기",   "清除",    "साफ़ करें",    "Очистить"]),
    ("Play",          ["Reproducir",  "Lire",          "Wiedergabe",   "Riproduci",    "Reproduzir",   "再生",        "재생",     "播放",    "चलाएं",       "Слушать"]),
    ("Play Next",     ["Reproducir a continuación","Lire ensuite","Als Nächstes","Riproduci dopo","Reproduzir em seguida","次に再生","다음에 재생","接着播放","अगला चलाएं","Играть следующим"]),
    ("Play Last",     ["Reproducir al final","Lire en dernier","Zuletzt","Riproduci per ultimo","Reproduzir por último","最後に再生","마지막에 재생","最后播放","अंत में चलाएं","Играть последним"]),
    ("Add to Playlist",["Añadir a lista","Ajouter à la playlist","Zur Playlist hinzufügen","Aggiungi alla playlist","Adicionar à playlist","プレイリストに追加","플레이리스트에 추가","添加到播放列表","प्लेलिस्ट में जोड़ें","Добавить в плейлист"]),
    ("Copy Link",     ["Copiar enlace","Copier le lien","Link kopieren","Copia link",   "Copiar link",  "リンクをコピー","링크 복사","拷贝链接", "लिंक कॉपी करें","Скопировать ссылку"]),
    ("Up next",       ["A continuación","À suivre",    "Als Nächstes", "A seguire",    "A seguir",     "次の曲",      "다음 곡",  "待播清单","आगे",         "Далее"]),
    ("Lyrics",        ["Letra",       "Paroles",       "Songtext",     "Testo",        "Letra",        "歌詞",        "가사",     "歌词",    "बोल",         "Текст"]),
    ("Not playing",   ["Sin reproducir","Aucune lecture","Keine Wiedergabe","Non in riproduzione","Nada tocando","再生していません","재생 중 아님","未播放","नहीं चल रहा","Не воспроизводится"]),
    ("Settings",      ["Ajustes",     "Réglages",      "Einstellungen","Impostazioni", "Ajustes",      "設定",        "설정",     "设置",    "सेटिंग्स",     "Настройки"]),
    ("Sign In",       ["Iniciar sesión","Se connecter","Anmelden",     "Accedi",       "Entrar",       "サインイン",  "로그인",   "登录",    "साइन इन करें", "Войти"]),
    ("Sign Out",      ["Cerrar sesión","Se déconnecter","Abmelden",    "Esci",         "Sair",         "サインアウト","로그아웃", "退出登录","साइन आउट करें","Выйти"]),
    ("Loading…",      ["Cargando…",   "Chargement…",   "Wird geladen…","Caricamento…", "Carregando…",  "読み込み中…", "로드 중…", "正在载入…","लोड हो रहा है…","Загрузка…"]),
    ("Nothing here.", ["No hay nada aquí.","Rien ici.","Hier ist nichts.","Niente qui.","Nada aqui.",   "何もありません。","항목이 없습니다.","这里没有内容。","यहाँ कुछ नहीं है।","Здесь пусто."]),
    ("Top Songs",     ["Canciones principales","Titres populaires","Top-Songs","Brani principali","Músicas principais","トップソング","인기곡","热门歌曲","टॉप गाने","Популярные песни"]),
    ("Song Name",     ["Canción",     "Titre",         "Titel",        "Titolo",       "Música",       "曲名",        "곡명",     "歌曲名称","गाने का नाम", "Название"]),
    ("Artist",        ["Artista",     "Artiste",       "Künstler",     "Artista",      "Artista",      "アーティスト","아티스트", "艺人",    "कलाकार",      "Исполнитель"]),
    ("Album",         ["Álbum",       "Album",         "Album",        "Album",        "Álbum",        "アルバム",    "앨범",     "专辑",    "एल्बम",       "Альбом"]),
    ("Genre",         ["Género",      "Genre",         "Genre",        "Genere",       "Gênero",       "ジャンル",    "장르",     "风格",    "शैली",        "Жанр"]),
    ("Year",          ["Año",         "Année",         "Jahr",         "Anno",         "Ano",          "年",          "연도",     "年份",    "वर्ष",        "Год"]),
    ("Time",          ["Duración",    "Durée",         "Zeit",         "Durata",       "Duração",      "時間",        "시간",     "时间",    "समय",         "Время"]),
    ("Made for You",  ["Hecho para ti","Fait pour vous","Für dich",    "Per te",       "Feito para você","あなたへのおすすめ","나를 위한 추천","为你推荐","आपके लिए","Для вас"]),
    ("History",       ["Historial",   "Historique",    "Verlauf",      "Cronologia",   "Histórico",    "履歴",        "기록",     "历史记录","इतिहास",      "История"]),
];

fn column(tag: &str) -> Option<usize> {
    let base = tag.split(['-', '_']).next().unwrap_or("");
    LANGS.iter().position(|l| *l == base)
}

/// `en` in the table's language `tag`, or itself when the language or the string has no entry.
pub fn tr_in<'a>(tag: &str, en: &'a str) -> &'a str {
    let Some(c) = column(tag) else { return en };
    TABLE.iter().find(|(k, _)| *k == en).map_or(en, |(_, v)| v[c])
}

/// `en` in the system language.
pub fn tr(en: &str) -> String {
    tr_in(crate::load::lang(), en).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_every_string() {
        for (k, v) in TABLE {
            for (i, s) in v.iter().enumerate() {
                assert!(!s.is_empty(), "{k}: empty {}", LANGS[i]);
            }
        }
    }

    #[test]
    fn falls_back_to_english() {
        assert_eq!(tr_in("de-DE", "Home"), "Start");
        assert_eq!(tr_in("de", "Settings"), "Einstellungen");
        assert_eq!(tr_in("en-US", "Home"), "Home");
        assert_eq!(tr_in("sw-KE", "Home"), "Home");
        assert_eq!(tr_in("fr", "No such string"), "No such string");
    }

    #[test]
    fn locales_become_apple_tags() {
        use crate::load::parse_locale as p;
        assert_eq!(p("de_DE.UTF-8"), "de-DE");
        assert_eq!(p("pt_BR@euro"), "pt-BR");
        assert_eq!(p("ja"), "ja");
        assert_eq!(p("C"), "en-US");
        assert_eq!(p("POSIX"), "en-US");
        assert_eq!(p(""), "en-US");
        assert_eq!(p("zh_CN.UTF-8"), "zh-CN");
    }
}
