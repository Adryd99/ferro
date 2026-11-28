# ADR-0062: Spazializzazione calcolata da Ferro, backend kira e nullo

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M8

## Contesto

Il design (§8) usa kira con bus e suoni 3D con attenuazione e panning, e un backend nullo per
l'headless che registra gli stessi valori. Kira 0.12.6 offre tracce spaziali, ma richiede una
sotto-traccia per emettitore e calcola tutto nel thread audio: l'attenuazione è una curva
scelta con un `Easing` (default `Linear`) su un'interpolazione in dB tra 0 e −60 dB fra distanza
minima e massima, il panning un modello a due orecchie regolato da `spatialization_strength`.
Questi valori non arrivano al log e il backend nullo non li può riprodurre.

## Decisione

- Ferro calcola **guadagno e pan** di ogni suono 3D (`ferro_audio::spatial`) e li passa al
  backend come volume e panning del suono: il log, il backend nullo e kira vedono gli stessi
  numeri. Il bus master è una sotto-traccia del main track di kira e i bus sfx, musica e voce
  sono sotto-tracce di master; il main track resta a 0 dB, così i suoi effetti vedono il mix
  finale e i quattro bus si comportano (e si misurano) allo stesso modo.
- **Attenuazione** con `d` = distanza dall'ascoltatore: 1 fino a `min_distance`, 0 da
  `max_distance`; in mezzo `Linear` = `(max − d)/(max − min)` oppure `Inverse` =
  `(min/d − min/max)/(1 − min/max)`, l'inversa della distanza spostata per arrivare a zero alla
  distanza massima senza salti (default `Inverse`).
- **Pan** = `x_locale / max(d, min_distance)` nello spazio dell'ascoltatore (+X a destra, −Z
  avanti, design §3), limitato a `[−1, 1]`: il seno dell'azimut; davanti, dietro e sopra sono al
  centro; vicino all'ascoltatore tende a 0 con continuità. Kira applica la sua legge a potenza
  costante.
- `AudioEngine::update(tick)` ricalcola le voci 3D attive con l'ultimo ascoltatore
  (`set_listener`) e l'ultima posizione (`set_position`); kira smussa i cambi in 10 ms.
- **Backend** (trait `AudioBackend`): `NullBackend` sempre; `KiraBackend` solo con la feature
  `audio-device` (`kira/cpal`, default di `ferro_audio`, ADR-0001), mai `cpal-realtime-dbus`.
  Kira resta una dipendenza anche in headless per la decodifica (nessuna libreria di sistema).
  `device_or_null()` apre il dispositivo predefinito e, se manca, ripiega sul backend nullo con
  un avviso: un PC senza uscita audio non blocca il gioco.

## Alternative considerate

- Tracce spaziali di kira: valori calcolati nel thread audio e non osservabili, una traccia per
  emettitore.
- Master come main track di kira: il volume del main track si applica dopo i suoi effetti, che
  quindi non vedono il mix finale, e il master non si può misurare come gli altri bus.
- HRTF, occlusione, effetto Doppler: nessun bisogno del trainer, fuori dalla v1.

## Conseguenze

- La matematica 3D si testa senza dispositivo; il backend kira si testa con il `MockBackend` di
  kira e un effetto sul main track che misura l'uscita di tutti i bus; un test di fumo suona un
  seno sul dispositivo reale e si salta se non c'è.
- `ferro_app` e `ferro_cli` inoltrano `audio-device` a `ferro_audio`; per farlo dipendono da
  `ferro_audio` senza le sue feature di default. Il test `headless_dependencies` di
  `ferro_audio` legge `cargo metadata --no-default-features` e fallisce se `cpal` o `alsa-sys`
  entrano nel grafo headless di qualunque crate del workspace.
