# ADR-0235: Repository pubblico su GitHub, pubblicazione di `main` e CI

- Stato: Accettata
- Data: 2026-11-30
- Milestone: M10 (decisione aperta di M0)
- Precisa: [ADR-0006](0006-sviluppo-parallelo.md) (il repository remoto, i push e "verde in CI")

## Contesto

ADR-0006 lasciava aperta la scelta del repository remoto, privato o pubblico (decisione aperta
del design). Fino ad allora "verde in CI" voleva dire "verde in locale su Windows e su Linux
(WSL)", e nessun push era permesso senza un remoto scelto dall'utente. Il 2026-11-30 l'utente
ha creato il repository pubblico `https://github.com/Adryd99/ferro` ("open source is the way").
Ha chiesto di nascondere il suo indirizzo email prima del push. Poi ha dato il permesso di
pubblicare `main` quando serve.

## Decisione

- **Repository**: `https://github.com/Adryd99/ferro`, pubblico. Si pubblica solo `main`. I branch
  delle tracce, i worktree e i branch di prova restano locali.
- **Email nascosta**: i commit pubblicati hanno come autore e committer l'indirizzo noreply di
  GitHub dell'utente. La storia locale non viene riscritta, perché i branch degli agenti in corso
  ne dipendono. Si pubblica invece una copia di `main`, il branch locale `publish/main`,
  riscritta con `git filter-branch --env-filter`: l'indirizzo personale diventa quello noreply,
  in autore e committer.
  - La riscrittura è deterministica: gli stessi commit in ingresso danno gli stessi hash in
    uscita. Ogni pubblicazione è quindi un fast-forward del `main` remoto (`git push origin
    publish/main:main`), senza push forzati.
  - Dal 2026-11-30 l'identità git del repository locale è già quella noreply, per tutti i
    worktree.
- **Git LFS**: i binari dei contenuti vanno su Git LFS come nel repository locale (145 oggetti,
  41 MB alla prima pubblicazione). Le immagini di riferimento, i modelli e i probe cotti sono
  tra questi binari.
- **CI**: il workflow `.github/workflows/ci.yml` (design §10) gira a ogni push su `main`.
  - Su Linux: fmt, clippy, build e test nelle due varianti, scenari del trainer, e le golden su
    lavapipe con tutto bloccato.
  - Su Windows: gli stessi controlli, senza golden. I runner non hanno una GPU, quindi i test
    che chiedono un adapter girano su WARP, il rasterizzatore software DX12 di Windows.
- **Regola di integrazione**: non cambia. Restano i cinque controlli in locale su Windows e WSL
  prima di ogni merge in `main` (ADR-0006). La CI è un controllo in più dopo la pubblicazione, e
  un suo fallimento si corregge su `main` con un commit nuovo.
- **WARP** (prima CI, 2026-11-30): WARP traduce uno shader in codice per la CPU al suo primo uso
  in un draw, non quando la pipeline viene creata. I controlli dei tempi che presuppongono
  pipeline già pronte si saltano quindi su WARP. Restano su lavapipe e sulle GPU vere
  ([ADR-0193](0193-precaricamento-degli-effetti-e-pipeline-pronte.md)).

## Alternative considerate

- **Riscrivere la storia locale** con l'indirizzo noreply: cambia gli hash di tutti i commit e
  rompe i branch e i worktree degli agenti in corso.
- **Repository privato**: l'utente ha scelto il pubblico.

## Conseguenze

- Il `main` pubblico ha gli stessi alberi del `main` locale ma hash diversi. Per confrontarli si
  usa `git diff` fra i due commit, non gli hash.
- Ogni pubblicazione riscrive di nuovo tutta la storia: circa 6 minuti per 350 commit su
  Windows. Il risultato è identico per i commit già pubblicati.
- Il repository pubblico rende pubblici anche i report delle milestone e gli ADR.
