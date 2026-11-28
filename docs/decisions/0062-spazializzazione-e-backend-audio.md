# ADR-0062: Spazializzazione calcolata da Ferro, backend kira e nullo

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M8

## Contesto

Il design (§8) usa kira con bus e suoni 3D con attenuazione e panning, e un backend nullo per
l'headless che registra gli stessi valori. Kira 0.12 offre tracce spaziali, ma richiede una
sotto-traccia per emettitore, usa una sola curva (interpolazione lineare in dB tra 0 e −60 dB tra
distanza minima e massima) e calcola il panning con un modello a due orecchie nel thread audio:
i valori non sono osservabili né riproducibili dal backend nullo.

## Decisione

- Ferro calcola **guadagno e pan** di ogni suono 3D (`ferro_audio::spatial`) e li passa al
  backend come volume e panning del suono: il log, il backend nullo e kira vedono gli stessi
  numeri. I bus sfx, musica e voce sono sotto-tracce del main track di kira; master è il main
  track.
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

- Tracce spaziali di kira: valori non osservabili, una traccia per emettitore, curva fissa.
- HRTF, occlusione, effetto Doppler: nessun bisogno del trainer, fuori dalla v1.

## Conseguenze

- La matematica 3D si testa senza dispositivo; il backend kira si testa con il `MockBackend` di
  kira e un effetto che misura l'uscita; un test di fumo suona un seno sul dispositivo reale e
  si salta se non c'è.
- `ferro_app` e `ferro_cli` inoltrano `audio-device` a `ferro_audio`.
