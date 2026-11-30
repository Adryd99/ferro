# ADR-0174: Impostazioni del giocatore — sensibilità importata, FOV, mirino, fuori dallo stato simulato

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisata da: [ADR-0176](0176-agganci-dei-giochi-per-il-gioco-in-finestra.md) (le impostazioni del file come
  aggancio `live_settings`, base di quelle del giocatore), [ADR-0177](0177-file-delle-impostazioni-del-giocatore.md)
  (i cambi del menu nel file dell'utente)

## Contesto

Il design (§12) vuole per il trainer "sensibilità importata da Valorant o CS2, FOV, mirino
personalizzato", e (§8) un menu delle impostazioni (sensibilità, FOV, volume, risoluzione, frame
cap). L'engine ha già i pezzi:

- `ferro_input::SensitivitySetting` (`Valorant(0.4)`, `Cs2(1.25)`, `DegreesPerCount(0.028)`,
  `CmPer360(cm: 40.8, dpi: 800)`, ADR-0050) e `LookSettings` (sensibilità, `invert_y`,
  `max_pitch`): configurazione della simulazione, scritta nello header di ogni registrazione, che
  si fissa **prima** di `start_recording` e resta tale fino alla fine, altrimenti la
  registrazione si ferma (ADR-0051, ADR-0052);
- `ferro_ui::CrosshairStyle`, il mirino di Valorant e CS2 con `validate` (ADR-0080);
- il componente `Camera` dell'onda del runtime ha un FOV verticale (`fov_y_degrees`).

L'input di un'app si installa dopo le sue funzioni di avvio, con le `LookSettings` di chi la
costruisce (`EngineInput::Live(look)`) o dello header di un replay (ADR-0140): un gioco non può
cambiarle dall'interno senza fermare la registrazione. Restano da decidere: dove sta il file e
che forma ha, chi lo legge e quando, cosa entra nello stato simulato, come si misura il FOV e
come si valida il file.

## Decisione

**Il file** è `content/settings.ron`, un file di gioco come prefab (ADR-0170) con il componente
`Settings`, che **nessuna scena istanzia**:

```ron
Prefab(
    components: {
        "Settings": (
            sensitivity: Valorant(0.4),
            invert_y: false,
            fov: Valorant,
            crosshair: (color: "#00FF00", thickness: 2.0, length: 6.0, gap: 3.0, dot: false),
        ),
    },
)
```

| Campo | Significato |
|-------|-------------|
| `sensitivity` | `SensitivitySetting` di `ferro_input`: la sensibilità del gioco da cui si importa |
| `invert_y` | mouse in avanti guarda in basso (default `false`) |
| `fov` | `FovSetting`: `Valorant` (103° orizzontali a 16:9), `Cs2` (90° orizzontali a 4:3, cioè 106,26° a 16:9), `Horizontal(gradi a 16:9)`, `Vertical(gradi)` (default `Valorant`) |
| `crosshair` | `CrosshairStyle` di `ferro_ui`, il formato del mirino dell'HUD (default il suo) |

Il FOV si risolve in un FOV verticale (`FovSetting::vertical_deg`), che resta fisso quando cambia
il rapporto d'aspetto, come in Valorant e CS2 (Hor+): a 16:9 il FOV orizzontale è quello scritto.
Le conversioni sono in `f64` con `libm` (`V = 2·atan(tan(H/2)·9/16)`).

**Fuori dallo stato simulato.** Le impostazioni sono del giocatore: se fossero un'entità della
scena, cambiare il colore del mirino o la sensibilità cambierebbe ogni hash fissato nei test e
farebbe divergere il replay di ogni sessione registrata. Nessun sistema le legge; le statistiche
usano il FOV della sessione (ADR-0173).

**Applicate all'avvio di una sessione di gioco**, da chi costruisce l'app dal vivo (il runner con
finestra della fase successiva), prima del tick 0:

- `settings::load(root)` legge e controlla il file: ogni problema con file, riga, colonna e campo;
- sensibilità e inversione diventano le `LookSettings` di `EngineInput::Live`
  (`Settings::look_settings`, oppure `settings::live_input(root)`), prima di `start_recording`:
  lo header della registrazione le porta, e un replay non legge il file;
- il FOV diventa `fov_y_degrees` della camera dell'occhio del giocatore
  (`Settings::vertical_fov_deg`);
- il mirino va all'HUD con `Screen::set_crosshair_style`.

Un cambio dal menu durante una sessione vale dalla sessione dopo: cambiare le `LookSettings` a
metà fermerebbe la registrazione (ADR-0052).

**Validazione.** `ferro validate` controlla il file come ogni prefab, con il tipo `Settings`
registrato dal gioco: campi, varianti (`Valorant`, `Cs2`, ...) e tipi, con posizione e "did you
mean". I controlli di valore sono `Settings::problems`: sensibilità finita e maggiore di zero,
FOV verticale fra 30° e 120°, mirino secondo `CrosshairStyle::validate`; `settings::load` li
restituisce con la posizione del campo e il test dei contenuti li esegue. Che `ferro validate`
esegua anche questi è la richiesta di ADR-0170: un aggancio dei giochi nei controlli della CLI.

## Alternative considerate

- **Un formato proprio** (`Settings(...)` alla radice): più corto, ma `ferro validate` non lo
  conosce ("not validated") finché i giochi non possono registrare formati; il prefab è
  controllato oggi.
- **Le impostazioni come entità della scena** (un figlio del giocatore, come l'arma): validate,
  ricaricate a caldo e lette dai sistemi, ma nello stato simulato, con i problemi detti sopra.
- **Un file dell'utente fuori dai contenuti** (la cartella di configurazione del sistema): utile
  con più giocatori sullo stesso PC; il design vuole tutto in testo nel repository. Si potrà
  aggiungere sopra questo (un `--settings` del runner con finestra).
- **FOV come numero** (solo orizzontale o solo verticale): i giocatori conoscono il FOV
  orizzontale del loro gioco, la camera vuole quello verticale; i preset evitano il conto.
- **Sensibilità applicata da un sistema al primo tick**: fermerebbe la registrazione, e un replay
  userebbe comunque lo header.

## Conseguenze

- Il trainer registra il componente `Settings` (`ferro schema Settings`) e dipende da `ferro_ui`
  per il mirino.
- Richieste: un aggancio di `Game` che dia al runner con finestra (`ferro run`, `ferro record`) le
  impostazioni dal vivo del gioco (`LookSettings`, FOV della camera, mirino), e l'aggancio dei
  controlli di valore in `ferro validate`.
- Test: lettura dei preset di sensibilità e FOV con i valori di Valorant e CS2, problemi con la
  posizione nel file, il file del trainer valido, un'app dal vivo costruita con le sue
  `LookSettings`.
