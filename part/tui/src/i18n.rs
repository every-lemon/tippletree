#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    En,
    Es,
    De,
    Fr,
}

pub const LANGUAGES: [Language; 4] = [Language::En, Language::Es, Language::De, Language::Fr];

const CATALOG: [(&str, [&str; 4]); 48] = [
    ("status.idle", ["idle", "inactivo", "bereit", "inactif"]),
    (
        "status.streaming",
        ["streaming", "recibiendo", "empfängt", "réception"],
    ),
    ("status.done", ["done", "listo", "fertig", "terminé"]),
    (
        "composer.placeholder",
        [
            "Ask Tipple to do anything",
            "Pídele a Tipple lo que sea",
            "Frag Tipple nach allem",
            "Demandez à Tipple n'importe quoi",
        ],
    ),
    (
        "overlay.settings",
        ["Settings", "Ajustes", "Einstellungen", "Paramètres"],
    ),
    (
        "overlay.memory",
        ["Memory", "Memoria", "Gedächtnis", "Mémoire"],
    ),
    (
        "overlay.permissions",
        [
            "Permissions",
            "Permisos",
            "Berechtigungen",
            "Autorisations",
        ],
    ),
    (
        "overlay.theme_editor",
        [
            "Theme editor",
            "Editor de temas",
            "Themen-Editor",
            "Éditeur de thème",
        ],
    ),
    ("overlay.image", ["Image", "Imagen", "Bild", "Image"]),
    ("overlay.help", ["Help", "Ayuda", "Hilfe", "Aide"]),
    (
        "overlay.sessions",
        ["Sessions", "Sesiones", "Sitzungen", "Sessions"],
    ),
    (
        "overlay.permissions.hint",
        [
            "config rules persist · session grants reset on a new session",
            "las reglas de configuración persisten · los permisos de sesión se reinician",
            "Konfigurationsregeln bleiben · Sitzungsfreigaben enden mit der Sitzung",
            "les règles de configuration persistent · les autorisations de session se réinitialisent",
        ],
    ),
    (
        "a11y.screen_reader_on",
        [
            "screen reader mode on: high contrast, reduced motion, reply announcements",
            "modo lector de pantalla activado: alto contraste, movimiento reducido, avisos de respuesta",
            "Screenreader-Modus an: hoher Kontrast, reduzierte Bewegung, Antwortansagen",
            "mode lecteur d'écran activé : contraste élevé, mouvement réduit, annonces de réponse",
        ],
    ),
    (
        "a11y.screen_reader_off",
        [
            "screen reader mode off",
            "modo lector de pantalla desactivado",
            "Screenreader-Modus aus",
            "mode lecteur d'écran désactivé",
        ],
    ),
    (
        "language.current",
        [
            "language: {code} ({label})",
            "idioma: {code} ({label})",
            "Sprache: {code} ({label})",
            "langue : {code} ({label})",
        ],
    ),
    (
        "language.unknown",
        [
            "unknown language `{input}` (available: {codes})",
            "idioma desconocido `{input}` (disponibles: {codes})",
            "unbekannte Sprache `{input}` (verfügbar: {codes})",
            "langue inconnue `{input}` (disponibles : {codes})",
        ],
    ),
    (
        "a11y.awaiting_approval",
        [
            "awaiting approval",
            "esperando aprobación",
            "wartet auf Freigabe",
            "en attente d'approbation",
        ],
    ),
    (
        "a11y.awaiting_review",
        [
            "awaiting review",
            "esperando revisión",
            "wartet auf Prüfung",
            "en attente de révision",
        ],
    ),
    ("overlay.approval", ["Permission required", "Permiso requerido", "Berechtigung erforderlich", "Autorisation requise"]),
    ("overlay.onboarding", ["Welcome to Tipple", "Bienvenido a Tipple", "Willkommen bei Tipple", "Bienvenue sur Tipple"]),
    ("overlay.rewind", ["Rewind to a user message", "Rebobinar a un mensaje", "Zu einer Nachricht zurücksetzen", "Revenir à un message"]),
    ("overlay.rewind_confirm", ["Rewind conversation", "Rebobinar conversación", "Unterhaltung zurücksetzen", "Revenir la conversation"]),
    ("overlay.search", ["Search workspace", "Buscar en el espacio", "Arbeitsbereich durchsuchen", "Rechercher dans l'espace"]),
    ("overlay.search_semantic", ["Search workspace · semantic", "Buscar en el espacio · semántico", "Arbeitsbereich durchsuchen · semantisch", "Rechercher dans l'espace · sémantique"]),
    ("overlay.review", ["Review file change", "Revisar cambio de archivo", "Dateiänderung prüfen", "Vérifier la modification"]),
    ("overlay.second_opinion", ["Second opinion", "Segunda opinión", "Zweitmeinung", "Deuxième avis"]),
    ("overlay.commands", ["Commands", "Comandos", "Befehle", "Commandes"]),
    ("overlay.files", ["Files", "Archivos", "Dateien", "Fichiers"]),
    ("overlay.skills", ["Skills", "Habilidades", "Fähigkeiten", "Compétences"]),
    ("overlay.checkpoints", ["Checkpoints", "Puntos de control", "Kontrollpunkte", "Points de contrôle"]),
    ("overlay.model_switcher", ["Model switcher", "Selector de modelo", "Modellauswahl", "Sélecteur de modèle"]),
    ("overlay.workspace", ["Workspace", "Espacio de trabajo", "Arbeitsbereich", "Espace de travail"]),
    ("overlay.command_palette", ["Command palette", "Paleta de comandos", "Befehlspalette", "Palette de commandes"]),
    ("overlay.error", ["Error", "Error", "Fehler", "Erreur"]),
    ("overlay.visual", ["Copy selection", "Copiar selección", "Auswahl kopieren", "Copier la sélection"]),
    ("settings.theme", ["Theme", "Tema", "Design", "Thème"]),
    ("settings.mouse_capture", ["Mouse capture", "Captura del ratón", "Mauserfassung", "Capture de la souris"]),
    ("settings.reduced_motion", ["Reduced motion", "Movimiento reducido", "Reduzierte Bewegung", "Mouvement réduit"]),
    ("settings.word_wrap", ["Word wrap", "Ajuste de línea", "Zeilenumbruch", "Retour à la ligne"]),
    ("settings.notifications", ["Notifications", "Notificaciones", "Benachrichtigungen", "Notifications"]),
    ("settings.notification_sound", ["Notification sound", "Sonido de notificación", "Benachrichtigungston", "Son de notification"]),
    ("settings.permission_mode", ["Permission mode", "Modo de permisos", "Berechtigungsmodus", "Mode d'autorisation"]),
    ("settings.hooks", ["Hooks", "Hooks", "Hooks", "Hooks"]),
    ("settings.skills", ["Skills", "Habilidades", "Fähigkeiten", "Compétences"]),
    ("settings.memory", ["Memory", "Memoria", "Gedächtnis", "Mémoire"]),
    ("settings.close", ["Close", "Cerrar", "Schließen", "Fermer"]),
    ("settings.modes_hint", ["auto: runs freely · ask: prompts on risky tools · plan: read-only", "auto: se ejecuta libremente · ask: pregunta en herramientas de riesgo · plan: solo lectura", "auto: läuft frei · ask: fragt bei riskanten Tools · plan: nur lesen", "auto : s'exécute librement · ask : demande pour les outils risqués · plan : lecture seule"]),
    ("settings.keys_hint", ["↑↓ select · ←→/Enter change · live preview", "↑↓ elegir · ←→/Enter cambiar · vista previa en vivo", "↑↓ wählen · ←→/Enter ändern · Live-Vorschau", "↑↓ choisir · ←→/Enter modifier · aperçu en direct"]),
];

impl Language {
    pub fn detect() -> Self {
        Self::detect_with(|key| std::env::var(key).ok())
    }

    pub fn detect_with<F: Fn(&str) -> Option<String>>(env: F) -> Self {
        let raw = [
            "TIPPLE_TREE_LANG",
            "TIPPLETREE_LANG",
            "LC_ALL",
            "LC_MESSAGES",
            "LANG",
        ]
        .into_iter()
        .filter_map(|key| env(key))
        .find(|value| !value.trim().is_empty())
        .unwrap_or_default();
        Self::from_code(&raw).unwrap_or(Language::En)
    }

    pub fn from_code(raw: &str) -> Option<Self> {
        let code = raw.trim().to_ascii_lowercase();
        let prefix = code.split(['_', '-', '.']).next().unwrap_or("");
        match prefix {
            "en" | "english" => Some(Language::En),
            "es" | "spanish" | "español" | "espanol" => Some(Language::Es),
            "de" | "german" | "deutsch" => Some(Language::De),
            "fr" | "french" | "français" | "francais" => Some(Language::Fr),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
            Self::De => "de",
            Self::Fr => "fr",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Es => "Español",
            Self::De => "Deutsch",
            Self::Fr => "Français",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::En => 0,
            Self::Es => 1,
            Self::De => 2,
            Self::Fr => 3,
        }
    }

    pub fn t(self, key: &str) -> &'static str {
        CATALOG
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, values)| values[self.index()])
            .unwrap_or("")
    }

    pub fn format(self, key: &str, replacements: &[(&str, &str)]) -> String {
        let mut text = self.t(key).to_string();
        for (name, value) in replacements {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text
    }

    pub fn codes() -> String {
        LANGUAGES
            .iter()
            .map(|language| language.code())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_language_from_environment() {
        let env = |pairs: Vec<(&'static str, &'static str)>| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert_eq!(Language::detect(), Language::detect());
        assert_eq!(
            Language::detect_with(env(vec![("LANG", "es_ES.UTF-8")])),
            Language::Es
        );
        assert_eq!(
            Language::detect_with(env(vec![
                ("LANG", "es_ES.UTF-8"),
                ("TIPPLE_TREE_LANG", "de")
            ])),
            Language::De
        );
        assert_eq!(
            Language::detect_with(env(vec![
                ("TIPPLE_TREE_LANG", "  "),
                ("LANG", "de_DE.UTF-8")
            ])),
            Language::De
        );
        assert_eq!(
            Language::detect_with(env(vec![("LANG", "C.UTF-8")])),
            Language::En
        );
        assert_eq!(Language::from_code("fr-CA"), Some(Language::Fr));
        assert_eq!(Language::from_code("zz"), None);
    }

    #[test]
    fn translates_known_keys_and_interpolates() {
        assert_eq!(Language::En.t("status.idle"), "idle");
        assert_eq!(Language::Es.t("status.idle"), "inactivo");
        assert_eq!(Language::De.t("overlay.settings"), "Einstellungen");
        assert_eq!(Language::Fr.t("overlay.memory"), "Mémoire");
        assert_eq!(Language::Es.t("missing.key"), "");
        let message =
            Language::Es.format("language.current", &[("code", "es"), ("label", "Español")]);
        assert_eq!(message, "idioma: es (Español)");
        assert_eq!(Language::codes(), "en, es, de, fr");
        for language in LANGUAGES {
            for (key, _) in CATALOG {
                assert!(
                    !language.t(key).is_empty(),
                    "missing {key} for {}",
                    language.code()
                );
            }
        }
    }
}
