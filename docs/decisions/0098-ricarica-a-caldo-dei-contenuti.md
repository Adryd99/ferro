# ADR-0098: Ricarica a caldo dei contenuti

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2 (usata da `ferro run`, M3)
- Precisata da: [ADR-0110](0110-camera-luci-ed-estrazione.md) (ricarica nel renderer: `reload` e
  `world_rebuilt` dell'estrazione)
- Precisata da: [ADR-0112](0112-runner-con-finestra.md) (ricarica in `ferro run`: schermate della UI, avvisi a schermo, nessuna ricostruzione mentre si registra)
- Precisata da: [ADR-0211](0211-arresto-con-motivo-e-file-di-collisione.md) (un `*.collision.ron` che la scena usa ricostruisce il mondo)

## Contesto

Il design (§5) vuole che in finestra i file RON si ricarichino a caldo (scene, materiali, stile,
particelle), così il giocatore vede subito le modifiche dell'agente; la tabella del §3 mette
`notify` fra le librerie. Un editor che salva un file produce più eventi (creazione, scrittura,
rinomina di un file temporaneo), su Windows e Linux in forme diverse. Serve sapere quali file sono
cambiati e cosa ricaricare, senza rompere il determinismo della simulazione.

## Decisione

**`ContentWatcher`** (`ferro_app`): `notify` + `notify-debouncer-full` (voci della tabella del
workspace) sulla cartella dei contenuti, ricorsivo, con un ritardo di raggruppamento (default
100 ms). `poll()` (senza attesa) e `wait(timeout)` restituiscono i file cambiati come `AssetPath`,
**ordinati e senza doppioni**; si ignorano le voci nascoste (un segmento che inizia con `.`, come i
file temporanei degli editor), le cartelle e i percorsi fuori dalla cartella. Una rimozione conta
come cambiamento. Gli errori del watcher tornano come `WatchError`.

**Politica** (`ReloadPlan::new(cambiati, dipendenze)`), con le dipendenze registrate dal
caricamento della scena (`SceneData::dependencies`, ADR-0094):

- scena o prefab cambiati → **si ricostruisce il mondo**: si ricarica la scena e si ricostruisce
  l'app da capo (tick 0, stesso seed). La simulazione riparte: nessuno stato vecchio si mescola al
  nuovo;
- materiale, stile o altri file usati (modelli, texture, HDRI, probe) → **solo il renderer** li
  ricarica; il mondo e la simulazione non cambiano;
- file che la scena non usa → ignorati (`unused`), così una scena diversa non si ricarica per
  errore. Se l'ultimo caricamento è fallito non ci sono dipendenze valide (`LoadError` non le
  porta): `ReloadPlan::after_failed_load(cambiati)` mette ogni cambiamento in `world`, cioè
  qualunque cambiamento riprova a caricare la scena.

Il watcher vive fuori dalla simulazione: riguarda solo `ferro run` (finestra) e non entra mai in
`ferro sim` o negli scenari, quindi tempi ed eventi del file system non toccano lo stato hashato.

## Alternative considerate

- Correggere il mondo vivo (sostituire solo i componenti cambiati): stato vecchio e nuovo
  mescolati, differenze parziali difficili da spiegare, e un mondo che nessun file descrive.
- Controllare le date di modifica a intervalli: lento con molti file e perde modifiche ravvicinate.
- `notify` senza raggruppamento: un salvataggio darebbe più ricariche.
- Ricaricare tutto a ogni cambiamento: una texture ritoccata farebbe ripartire la partita.

## Conseguenze

- `ferro run` (M3) chiama `wait`/`poll` a ogni frame, poi applica il `ReloadPlan`: ricostruzione
  dell'app o ricarica nel renderer.
- I formati di altre crate (suoni, HUD, input) finiscono per ora in `unused`; le onde che li
  integrano nell'app estenderanno la politica.
- I test del watcher girano senza finestra su una cartella temporanea (anche in WSL, su ext4).
