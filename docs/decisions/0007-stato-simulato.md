# ADR-0007: Cosa entra nello stato simulato — hitbox, animazione, particelle

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0 (vale da M5)
- Precisata da: [ADR-0150](0150-particelle-formato-e-simulazione.md) (particelle senza stato,
  seed dell'istanza combinato con quello del file)

## Contesto

La simulazione è deterministica e hashata a ogni tick (design §4). Il design non dice se
animazioni e particelle influenzano la simulazione; se le hitbox seguissero le ossa,
l'animazione dovrebbe girare nel tick, e le particelle su GPU non sono deterministiche tra
driver diversi.

## Decisione

- **Hitbox v1**: forme semplici (sfera, box, capsula) definite nel prefab, solidali alla
  trasformazione dell'entità e non alle ossa.
- **Animazione**: solo visiva, valutata nell'estrazione per il renderer. Non scrive mai nello
  stato simulato. Se in futuro servono hitbox guidate dallo scheletro, la valutazione
  dell'animazione passa nel tick con tempo fisso (nuovo ADR).
- **Particelle e decals**: solo visivi. La simulazione su GPU non viene mai riletta dalla CPU
  né usata dal gameplay; il seed per emettitore rende le immagini riproducibili sullo stesso
  driver (golden su lavapipe, ADR-0008).
- La regola vale per tutto ciò che è "come si vede": interpolazione, LOD, culling, post.

## Alternative considerate

- Hitbox sulle ossa da subito: animazione nel tick, più costo e più rischio per il determinismo,
  senza un bisogno del trainer (i bot hanno testa e busto rigidi).

## Conseguenze

- Lo stato hashato contiene solo componenti della simulazione; i dati visivi derivati non
  sono componenti registrati come stato.
