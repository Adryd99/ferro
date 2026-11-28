# ADR-0012: RNG deterministico e sotto-stream per sistema

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M1

## Contesto

Il design (§4) chiede un solo RNG per mondo (`rand_pcg`), seminato dalla scena o da
`--seed`, con sotto-stream per sistema derivati dal seed. Non sceglie la variante PCG, la
derivazione degli stream né gli algoritmi di campionamento, che però determinano i valori
generati e quindi gli hash di ogni tick.

## Decisione

- **Generatore**: `rand_pcg::Pcg64Dxsm` (PCG "CM DXSM 128/64", il `PCG64DXSM` di NumPy):
  128 bit di stato, uscita a 64 bit, vettori di riferimento nei test di `rand_pcg`; la
  funzione di uscita DXSM attenua la correlazione tra stream diversi.
- **Risorsa `WorldRng`**: il seed del mondo e una mappa ordinata (`BTreeMap`) nome → stream.
  `stream("spawner")` crea lo stream al primo uso **solo da (seed, nome)**: lo stato e il
  parametro di stream di PCG (`Pcg64Dxsm::new(stato, stream)`) sono XXH3-128 di
  `"ferro.rng.v1" ‖ seed (u64 little endian) ‖ nome (UTF-8)` con seed XXH3 0 e 1. Quando e in
  che ordine i sistemi chiedono i loro stream non conta, e un sistema nuovo con il suo stream
  non cambia i numeri degli altri.
- **`Rng::from_seed(u64)`** (generatore singolo, per strumenti e test) usa `seed_from_u64` di
  `rand_core`, che la libreria dichiara stabile.
- **Campionamento** (fa parte del contratto: cambiarlo cambia gli hash):
  - `unit_f32()` in [0, 1): i 24 bit alti di `next_u64` × 2⁻²⁴;
  - interi in un intervallo (`range(a..b)`, `range(a..=b)`, `index(n)`): metodo di Lemire
    su `u64`, senza bias; intervalli vuoti sono un panic (come per le slice);
  - `f32` in `a..b`: `a + (b - a) · unit_f32()`, riportato sotto `b` se l'arrotondamento lo
    raggiunge; `a..=b` limitato a `[a, b]`;
  - `chance(p)`: `unit_f32() < p`; `shuffle`: Fisher–Yates dall'ultimo elemento;
    `choose`: elemento `index(len)`.
- **Serializzazione**: stato e stream di ogni generatore come 32 cifre esadecimali (un `u128`
  non entra in un numero JSON); così `WorldRng` è una risorsa registrabile e il suo stato
  entra nello snapshot e nell'hash (ADR-0011).

## Alternative considerate

- `Pcg64` (XSL-RR): stream con incrementi diversi possono essere correlati.
- `Pcg32`: uscita a 32 bit, `u64` richiede due passi.
- Generatori crittografici (ChaCha): più lenti, la sicurezza non serve.
- Crate `rand` per le distribuzioni: una dipendenza in più i cui algoritmi possono cambiare
  valori tra versioni minori; poche funzioni scritte qui sono più semplici da fissare.
- Uno stream principale condiviso da tutti i sistemi: aggiungere una chiamata in un sistema
  cambierebbe i numeri di tutti quelli dopo.

## Conseguenze

- I test fissano i primi valori di `from_seed` e di uno stream derivato: aggiornare
  `rand_pcg`, `rand_core` o `xxhash-rust` che li cambia è una rottura da trattare come tale.
- I sistemi prendono `world.resource_mut::<WorldRng>().stream("nome")` con un nome stabile
  per sistema.
