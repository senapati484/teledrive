use crate::{
    drive::size,
    esc,
    layout::{icon, tr, LANGUAGES},
    App,
};
pub fn page(a: &App) -> String {
    let mut rows = String::new();
    for k in ["account", "appearance", "language", "storage", "about"] {
        rows += &format!(
            "<button data-act='section' data-key='{k}' aria-current='{}'>{}</button>",
            if a.settings == k { "page" } else { "false" },
            tr(a, &format!("settings.nav.{k}"))
        );
    }
    let active = a.settings.as_str();
    let content=match active{
 "appearance"=>{let mut choices=String::new();for k in ["light","dark","system"]{choices+=&format!("<button data-act='setting' data-key='theme:{k}' aria-pressed='{}' {}><strong>{}</strong><small>{}</small></button>",a.theme==k,if a.can("set_setting"){""}else{"disabled"},tr(a,&format!("settings.appearance.themes.{k}.label")),tr(a,&format!("settings.appearance.themes.{k}.description")));}format!("<p>{}</p><h3>{}</h3><div class='settings-choices'>{choices}</div>",tr(a,"settings.appearance.description"),tr(a,"settings.appearance.themeMode.title"))},
 "language"=>{let opts=LANGUAGES.iter().map(|(k,n)|format!("<option value='{k}' {}>{n}</option>",if a.lang==*k{"selected"}else{""})).collect::<String>();format!("<p>{}</p><label for='language'>{}</label><select id='language' {}>{opts}</select>",tr(a,"settings.language.description"),tr(a,"settings.language.activeLanguage"),if a.can("set_setting"){""}else{"disabled"})},
 "storage"=>format!("<p>{}</p><strong>{}</strong>",tr(a,"settings.storage.totalUsed"),a.usage.map(size).unwrap_or_else(||"Not reported".into())),
 "about"=>"<img src='./teledrive.png' width='52' height='52' alt=''><h3>TeleDrive</h3><p>RE-TeleDrive · GPL-3.0</p>".into(),
 _=>format!("<p>{}</p><strong>{}</strong>{}{}",tr(a,"settings.account.description"),esc(a.name.as_deref().unwrap_or("Telegram")),if a.can("lock"){"<p><button data-act='lock'>Lock TeleDrive</button></p>"}else{""},if a.can("logout"){format!("<p><button data-act='logout'>{}</button></p>",tr(a,"settings.logout.button"))}else{String::new()}),
 };
    format!("<h1>{}</h1><button data-act='nav' data-key='drive'>{} {}</button><div class='settings-wrap'><nav class='settings-nav'>{rows}</nav><section class='settings-card'><h2>{}</h2>{content}</section></div>",tr(a,"settings.page.title"),icon("back"),tr(a,"settings.page.backToDrive"),tr(a,&format!("settings.nav.{active}")))
}
