# ADR-0177: File delle impostazioni del giocatore, fuori dalla cartella dei contenuti

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisa: [ADR-0112](0112-runner-con-finestra.md) (le impostazioni del menu si salvano) e
  [ADR-0174](0174-impostazioni-del-giocatore.md) (l'alternativa "un file dell'utente fuori dai
  contenuti" diventa il posto dove il gioco in finestra salva i cambi del menu)

## Contesto

ADR-0112 non salva le impostazioni del menu ("valori iniziali dalla riga di comando, non salvate
su disco in v1"); ADR-0174 tiene le impostazioni del trainer in `content/settings.ron`, un file di
gioco nel repository, e rimanda un file dell'utente "sopra questo". Il trainer giocabile vuole che
sensibilità, FOV, mirino, volume e frame cap scelti dal menu restino alla partita successiva. I
contenuti sono del gioco (versionati, uguali per tutti, ricaricati a caldo, controllati da `ferro
validate`): scriverci le scelte di un giocatore sporcherebbe il repository e cambierebbe i file
che i test leggono. Restano da decidere: dove sta il file, che forma ha, quando si legge e si
scrive, cosa succede se è rotto e cosa vince fra gioco, file e riga di comando.

## Decisione

**Dove.** Un file per gioco nella cartella di configurazione dell'utente:

| Sistema | File |
|---------|------|
| Windows | `%APPDATA%\Ferro\<gioco>\settings.ron` |
| Linux e altri | `$XDG_CONFIG_HOME/ferro/<gioco>/settings.ron`, altrimenti `$HOME/.config/ferro/<gioco>/settings.ron` |
| macOS | `$HOME/Library/Application Support/Ferro/<gioco>/settings.ron` |

`ferro_app::session::user_settings_file(gioco)` lo calcola dalle variabili d'ambiente (fuori dalla
simulazione: è il runner che le legge, mai un sistema); senza le variabili non c'è file e le
impostazioni non si salvano. `ferro run --settings FILE` e `ferro record --settings FILE` ne usano
un altro (prove, più giocatori sullo stesso PC). I test passano sempre un file in una cartella
temporanea: nessun test legge o scrive il file vero dell'utente.

**Forma.** RON con i soli campi scelti dal giocatore, tutti facoltativi:

```ron
// Ferro: le impostazioni del giocatore di angle_trainer, scritte dal menu.
PlayerSettings(
    sensitivity: Valorant(0.35),
    invert_y: false,
    fov: 70.5328,
    crosshair: (color: "#00FF00", thickness: 2.0, length: 5.0, gap: 2.0, dot: false,
                outline: (thickness: 1.0, opacity: 0.5)),
    volume: 80.0,
    frame_cap: 0,
    vsync: false,
)
```

`sensitivity` è un `SensitivitySetting` di `ferro_input` (`Valorant`, `Cs2`, `DegreesPerCount`,
`CmPer360`), `fov` il FOV verticale in gradi, `crosshair` il formato del mirino di `ferro_ui`,
`volume` da 0 a 100, `frame_cap` in fps (0 nessuno). Un campo assente lascia il valore sotto (del
gioco o dell'engine).

**Lettura**, all'avvio della sessione: campi sconosciuti, tipi e varianti sbagliati sono errori con
file, riga, colonna e campo (il dialetto RON dei contenuti, `implicit_some`); valori fuori dai
limiti (sensibilità non positiva, FOV fuori da 1°–179°, volume fuori da 0–100, mirino secondo
`CrosshairStyle::validate`) sono errori del loro campo. I limiti del FOV sono uno solo
(`session::FOV_RANGE`) per il file, il menu (che rifiuta un FOV orizzontale il cui verticale ne
esce) e `--fov`: ciò che il menu salva, il file lo rilegge. Un file che non si legge **non ferma la
partita**: le sue diagnostiche restano a schermo come avviso e vanno nel log, la partita usa le
impostazioni del gioco, e il file non si riscrive finché il giocatore non lo corregge (una sua
modifica a mano non si perde). Un file che non esiste è il caso normale.

**Precedenza**: engine < gioco (`live_settings`, ADR-0176) < file del giocatore < riga di comando.
I valori della riga di comando valgono per quell'esecuzione e non entrano nel file.

**Scrittura**: a ogni cambio accettato dal menu delle impostazioni, il campo cambiato entra nel
modello del file (gli altri restano come erano nel file) e il file si riscrive intero: prima in
`settings.ron.tmp` accanto, poi rinominato, così un'interruzione non lascia mai un file a metà. La
cartella si crea se manca. Un errore di scrittura è un avviso a schermo; la partita continua con il
valore nuovo.

**Cosa vale quando** (ADR-0176): sensibilità e inversione dal prossimo mondo, il resto subito.

## Alternative considerate

- **Salvare in `content/settings.ron`**: scrive nel repository e nei file che i test fissano; il
  file del gioco resta la base uguale per tutti.
- **Un file accanto all'eseguibile o nella cartella corrente**: cambia con il punto da cui si lancia
  `ferro run`; la cartella dell'utente è quella che i giochi usano.
- **La crate `dirs`**: una dipendenza per tre variabili d'ambiente, che restano controllabili nei
  test con una funzione pura.
- **Il formato `Settings` del trainer** (`Prefab(components: { "Settings": ... })`): è del gioco
  (FOV come `FovSetting`, nessun volume); il file dell'utente è dell'engine e vale per ogni gioco.
- **Salvare tutte le impostazioni, non solo quelle scelte**: una base del gioco cambiata dopo non
  arriverebbe mai al giocatore che non ha toccato quel campo.
- **Salvare alla chiusura**: un crash perderebbe i cambi; il file è piccolo e si scrive solo nei
  menu.
- **Un file rotto sostituito da uno nuovo**: perderebbe la modifica a mano che l'ha rotto.

## Conseguenze

- `ferro_app::session`: `UserSettings` (lettura con diagnostiche, scrittura atomica, `record` del
  campo cambiato), `user_settings_file`, `SessionOptions::settings_file`.
- `ferro run` e `ferro record` hanno `--settings FILE`; `--volume` e `--frame-cap` non hanno più un
  valore di default sulla riga di comando (un default sostituirebbe sempre il file).
- Test: percorso per sistema dalle variabili d'ambiente, lettura con posizioni, valori fuori dai
  limiti, precedenza, scrittura del solo campo cambiato, file rotto non sovrascritto, file che
  sopravvive a una nuova sessione.
