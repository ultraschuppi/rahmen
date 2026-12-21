# Rahmen-App (Tizen)

Die App für den Samsung EM32DX, übernommen aus
[partridgeworks/tesserae.em32dx](https://github.com/partridgeworks/tesserae.em32dx) (Ordner `app/`,
Stand 5329a65, MIT-Lizenz, siehe LICENSE und NOTICES.md).

rahmen bettet diese Dateien ein, schreibt beim Bauen `config.json` (Adresse des Servers) und die
Versionsnummer in `config.xml` und signiert das Paket mit dem Samsung-Zertifikat, das man in der
Web-App unter Einstellungen › Rahmen-App hochlädt (`src/tizen.rs`). Tizen Studio braucht man dafür
nicht.

Neue Version übernehmen: `app/` aus tesserae.em32dx hierher kopieren, `config.json` weglassen,
neue Dateien in `APP_FILES` in `src/tizen.rs` eintragen. Der Server baut die App dann beim nächsten
Start neu.
