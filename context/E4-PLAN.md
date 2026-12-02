# E4 — Integración · plan de ejecución

> **Pieza A: reglas escritas como patrones** —DSL en `rules!`, matcher AC, red de
> discriminación estática y `bindings` por paso—. La integración se diseña
> después, en la última sección. Estado del motor → [`STATUS.md`](STATUS.md).

## El problema

Hoy una regla es una función `fn(&mut Arena, ExprId, &Assumptions)` que
destructura el árbol a mano, y `rewrite.rs` prueba **todas** en cada nodo, en
orden de declaración: ~32,5 ns por regla. No se espera a Rubi porque (1) sus
~6700 reglas cuelgan todas de `integrar`: ~220 µs de barrido por nodo e
iteración, y un índice por cabeza no filtra nada; (2) cada regla con cuerpo
Rust escrita antes del DSL es deuda a migrar; y (3) un cuerpo Rust no puede
publicar que en la cadena `u = x^{2}+1` y `n = 3`: un patrón lo sabe por construcción.

## Criterio de salida de la pieza A

```
entrada:  \frac{d}{dx}\left(\left(x^{2}+1\right)^{3}\right)
salida:   6x\left(x^{2} + 1\right)^{2}        idéntica a E3, mismos 4 pasos
paso 1:   la cadena, con bindings  u = x^{2}+1 · n = 3, pintados con KaTeX en /motor
red:      proptest «la red nunca descarta una regla que encaja» en verde
escala:   7000 reglas sintéticas con forma de Rubi → sweep/normal-form ≤ 2× su valor con 30
WASM:     ≤ +30 KB brotli sobre la línea base de la fase 0
corpus:   las trazas de los 112 casos, idénticas byte a byte salvo el campo nuevo
```

## Decisiones, con lo que se descartó

### D1 · Un patrón compila a datos estáticos, no a código por regla

**Elegido:** tablas `&'static` y **un** matcher genérico: un solo código de
matching que probar, el WASM crece como datos, y la misma forma la puede emitir
un conversor de Rubi. **Descartado:** código especializado por regla (más rápido
por intento, pero ~300 B de WASM por regla y el AC reimplementado 6700 veces);
cadenas parseadas al arrancar (prohibido por `01-rust-principles.md` §5 y §8).

### D2 · Sintaxis: sufijos `_`, la que ya enseña `01-rust-principles.md` §5
**Descartado:** patrones en LaTeX (símbolos de una letra, multiplicación
implícita, ninguna forma de decir «cualquier entero» ni de escribir una guarda,
y el macro atado a `ms-parse`); sigilos `?u` (funcionan, pero las reglas de Rubi
cambiarían de notación y no se podrían auditar línea a línea contra su fuente).

```rust
rules! {
    // Forma 3 — patrón y plantilla. Declarativa entera; bindings automáticos.
    #[id = "derivative-chain"] #[title = "…"] #[step = r"…"] #[hide(x)]
    pattern derive_chain = derivar(u_ ^ n_: int, x_: sym)
        => n_ * pow(u_, eval(n_ - 1)) * derivar(u_, x_)  where contains(u_, x_), distinct(u_, x_);
    // Forma 2 — patrón sólo como forma; el cuerpo Rust recibe las ligaduras.
    #[id = "derivative-sum"] … #[on(derivar(_ + us__, x_: sym))]
    fn derive_sum(arena: &mut Arena, b: &Bindings, a: &Assumptions) -> RuleResult { … }
    // Forma 1 — lo de hoy: cuerpo sin patrón. Rama comodín de la red.
    #[id = "integer-gcd"] … fn compute_gcd(arena: &mut Arena, id: ExprId, a: &Assumptions) -> RuleResult { … }
}
```

- `u_` liga **una** expresión; repetida exige la misma (hash-consing: comparar
  dos `u32`). `_` liga sin publicar.
- `us__` liga **uno o más** argumentos, sólo dentro de `Plus`/`Times` y a lo sumo
  uno por aplicación (D4). Se publica como la suma o el producto absorbido.
- `b_.` es opcional y vale el neutro de su posición (0 en `Plus`, 1 en `Times` y
  en el exponente): `(a_. + b_.*x_)^m_.` encaja con `x` sola.
- `n_: int | rat | num | sym` restringe el átomo, y la red lo aprovecha.
- A la derecha: variables, enteros, cabezas, `eval(…)` —aritmética sobre
  ligaduras numéricas al instanciar, con `ms-num` y comprobada— y un vocabulario
  **cerrado** de constructores (`pow`…) que hacen lo que hoy hacen los cuerpos
  (`x^{1}` → `x`). Sin `eval`, el paso enseñaría `x^{3-1}`.
- Se publican todas las variables con nombre, en orden de primera aparición;
  `#[hide(x)]` lo dice en voz alta. Lo visible es el default, como `#[silent]`.

### D3 · Guardas y suposiciones por tipos (invariante 1)

Una guarda devuelve `Verdict { Holds, Unknown, Fails }`, **sin** `From<bool>` ni
`Default`, y el matcher sólo dispara con `Holds`: un «no sé» nunca dispara. Las
**sintácticas** (`free_of`, `contains`, `distinct`, `ne(m_, -1)`) miran el
árbol. Las **semánticas** (`nonzero`, `positive`, `real`) sólo existen como
llamada a `ms_assume::Assumptions`, que ya separa «sé que no» de «no sé». El
escape `custom(path)` exige `fn(&Arena, &Bindings, &Assumptions) -> Verdict`: no
se puede escribir una guarda que no reciba el contexto. Lo que el tipo **no**
sabe es si la regla *necesitaba* la guarda; eso lo descubre Lean al demostrarla
(`03-lean-verification.md` §2), y no se finge otra cosa.

### D4 · Matching AC: una variable de resto, en orden canónico

**Elegido:** `u_` liga un argumento y un solo `us__` por aplicación absorbe el
resto: polinómico y predecible; la fase 1 comprueba que es lo que Rubi usa.
**Descartado:** semántica `Flat` completa —cualquier `u_` absorbe una sub-suma:
particiones de Bell y ninguna ligadura obviamente «buena»—; unificación AC por
sistemas diofánticos —resuelve unificación, y el sujeto siempre es ground—.

**Algoritmo.** El sujeto es canónico: aplanado y ordenado por `Arena::compare`
(rango → cabeza → argumentos). El macro ordena en compilación los argumentos del
patrón: primero los **rígidos** sin variables (búsqueda binaria por id, sin
ramificar), luego los de **cabeza fija** (sólo contra el tramo contiguo del
sujeto con esa cabeza, que el orden canónico deja junto), luego las `u_`
libres, y `us__` se lleva lo que queda. Cada guarda se evalúa en cuanto sus
variables están ligadas y **es parte del backtracking**.
**Cota.** O(∏ rᵢ), rᵢ = tamaño del tramo de cada argumento no rígido; peor caso
O(nᵏ⁻¹) con k argumentos de patrón (k ≤ 4 hoy). Un presupuesto de intentos
**contado, no cronometrado**, corta lo patológico con
`RuleError::MatchBudgetExhausted { rule }`, nunca con un «no encaja» silencioso.
**Qué ligadura gana.** La primera completa, guardas incluidas, en ese orden fijo
de patrón × posiciones ascendentes del sujeto: función pura de (regla, sujeto
canónico, suposiciones). No depende de los `ExprId`, que cambian con el orden de
construcción, y nada itera un `HashMap`. La traza no cambia entre ejecuciones.
**El matcher toma `&Arena`, no `&mut`**: `us__` liga una vista
(`Bound::Seq { head, args }`) que sólo se materializa al instanciar o publicar;
es `Sync` por firma (§7). Su entrada exige `Canonical`: la poda por tramos es
una precondición, y por §3 va en el tipo.

### D5 · Red de discriminación: trie imperfecto con firma AC, emitido por `rules!`

**Claves** (enum cerrado; la conversión desde `Head` enumera, sin `_ =>`):
`Int(i64)`, `AnyInt`, `AnyRat`, `AnySym`, `App { head, arity }`, `Ac(head)`,
`UserFn` —sin el `SymId`, que es de la arena del usuario: ningún patrón nombra
una función suya— y `Star`.
- Una aplicación AC **no se desciende**: es `Ac(head)` más una **firma** —cuántos
  argumentos rígidos de cada clase de cabeza exige— que el sujeto debe cubrir.
  Sin ella, todo integrando producto sería candidato de toda regla con raíz `Times`.
- Lo que puede encajar con otra cabeza (`b_.`, degeneración) es `Star`: la red
  **sólo** yerra por exceso. La forma 1 cuelga de `Star` en la raíz.

**Preserva el orden semántico:** la consulta devuelve índices de regla
ascendentes y se prueban en ese orden. Si la red nunca descarta una regla que
encaja, «primera que dispara entre candidatas» **es** «primera del barrido
lineal», y esa equivalencia es un test (fase 5). **Forma:** `Net { nodes, edges,
leaves }`, todo `&'static`, aristas ordenadas por clave. Estimación: ~10 claves
por regla con prefijos compartidos → ~300 KB crudos con 7000 reglas; la fase 6
lo mide.
**Descartado:** índice por cabeza raíz (las 6700 de Rubi empiezan igual); red AC
perfecta (meses para afinar un filtro que ya será barato); construirla en
runtime (viola «cero tabla dinámica» y la paga cada Worker al arrancar);
`build.rs` sobre `set.rs` (re-parsear el fuente que el macro ya tiene en la mano).

### D6 · Dónde vive: un crate nuevo, `ms-pattern`

`02-architecture.md` §2 pone la red en `ms-core`. **Se desvía con motivo:** las
guardas semánticas necesitan `ms-assume`, que depende de `ms-core`, y `ms-core`
es «el contrato que nunca debe cambiar»; un matcher que crecerá con cada familia
de Rubi es lo contrario. En `ms-rules` mezclaría algoritmo y lista ordenada, y
`set.rs` ya pasa de 900 LOC.
`ms-core, ms-num ← ms-assume ← ms-pattern ← ms-rules`, y `ms-rules-macro →
ms-pattern` en el host, con la feature `build` (el constructor de la red), que no
entra en el `.wasm`. `deny.toml`: `ms-pattern` con
`wrappers = ["ms-rules", "ms-rules-macro"]`, y añadido a los de `ms-core`,
`ms-num` y `ms-assume`. **`ms-verify` no aparece**, igual que no ve `ms-rules`.

### D7 · `bindings` en el contrato: array, no objeto

En `result.rs`, `TraceStep.bindings: Vec<BindingDoc>` con
`BindingDoc { name: String, expr: Value, latex: String }`; en `types.ts`,
`bindings: Binding[]` con `interface Binding { name: string; expr: Expr; latex: string }`.
Vacío en la forma 1, porque no hubo patrón.
**Descartado:** el objeto `{ "u": …, "n": … }` del boceto de
`02-architecture.md` §3: su orden depende de una feature de `serde_json` y del
motor de JS, y el orden de lectura (`u` antes que `n`) se perdería.
**Choque de nombres con la fase 7 de E3**, cuyo plan decía «`bindings` entrando
al contrato» para el entorno del bloque (`a := 2`). En curso, sólo ha añadido
`ResultKind::Definition`; si algún día publica su entorno, va a nivel de
documento y con otro nombre (`definitions`): lo que un patrón ligó en **un
paso** y lo que el usuario definió para **un bloque** son dos cosas.

### D8 · Migración sin big-bang

Las tres formas conviven en el **mismo** `rules!` y en el mismo orden.
`Rule::apply` pasa a `matcher: Matcher { Body(fn…), Pattern(&PatternRule) }`.
Una migración es correcta si la traza del corpus no cambia **ni un byte**.

| Reglas | Destino | Por qué |
|---|---|---|
| `derivative-constant`, `-variable`, `-power`, `-chain`, `product-with-zero` | Forma 3 | Sintácticas; la cadena es el escaparate de `bindings` |
| `derivative-sum`, `-product`, `-constant-multiple` | Forma 2 | Reparten sobre *todos* los argumentos: con `c_` saldría una constante por paso y la traza cambiaría |
| fracciones, plegados, `identity-element`, `like-terms`, `round-to-digits` | Forma 2, sólo `#[on]` | Calculan mcd, mcm o redondeos; ningún patrón lo expresa, pero su forma sí, y eso las indexa |
| ecuaciones, `polynomial-*`, `integer-gcd`, `derivative-unsupported` | Forma 1, por ahora | Pasan por `ms-alg`/`ms-solve`; indexarlas no compra nada hoy |

## Escala Rubi (lo que se decide ahora, no la integración)

- **Cómo se expresa:** un conversor offline en `ms-cli` lee las reglas de Rubi
  —escritas en el lenguaje del CAS comercial— y **genera fuente `rules!`
  versionada**, partida por capítulo. Descartado leerlas en `build.rs` en cada
  compilación: un cambio de Rubi no tendría diff revisable y cada build
  parsearía 6700 reglas de una sintaxis ajena. El título sale de la **sección**
  de Rubi (el macro lo sigue exigiendo) y el `step`, del propio patrón.
- **El coste real son sus utilidades, no sus reglas.** Los lados derechos llaman
  a cientos de funciones auxiliares (simplificar, distribuir, expandir el
  integrando…); expresar el izquierdo no sirve si el derecho no se puede
  instanciar. La fase 1 lo cuenta.
- **Licencia, antes de copiar una línea:** (1) el `LICENSE` del repositorio de
  reglas en el commit que se fije, y que cubra los archivos de reglas y no sólo
  el paquete; (2) la de la batería de tests, que es otro repositorio y otro
  origen; (3) MIT exige conservar el aviso en «partes sustanciales», y el
  `.wasm` lo es: el aviso viaja con el sitio; (4) `cargo deny` sólo mira crates,
  así que esto queda escrito en `engine/THIRD-PARTY.md`.
- **La medida que dice si la red rinde**, con las 7000 reglas sintéticas de la
  fase 6: (a) `sweep/normal-form` con red ≤ 2× su valor con 30 reglas (el
  barrido lineal serían ~230 µs); (b) **candidatas probadas por regla que
  encaja**, la precisión del filtro. Si (b) pasa de ~20, la firma AC no basta.

## Fases

Las que tocan `ms-core`, `ms-serialize`, `ms-wasm` o `types.ts` (5, 7, 8)
empiezan **cuando la fase 7 de E3 esté integrada**. La 1 va en paralelo con la
0, y la 4 con la 3a/3b; la ruta crítica es 1 → 2 → 3a → 3b → 5 → 6.

- **0 · La línea base existe y se puede restar** · `ms-builder`. Las cifras de
`STATUS.md` son de otra sesión y **no se restan**. Añadir
`rewrite/e3-exit-criterion` (la derivada de la cadena) al bench, que no toca el
motor; guardar el commit de partida en un worktree (`git worktree add
../e4-base`), y medir `rewrite/*`, `sweep/normal-form` con 3…30 reglas y ns por
regla, WASM crudo y brotli, tests, corpus y reglas. *Hecho cuando* esas cifras
están en este archivo, en una tabla «Al abrir E4». Toda medida posterior corre **base y rama en la misma sesión**.
- **1 · Sabemos si el DSL expresa Rubi** (spike, ≤ 3 h) · `ms-engineer`. Primero
la licencia (§Escala, puntos 1–3); si no está clara, se para y se pregunta.
Descarga fuera del repo. Contar, en el capítulo algebraico y en total: reglas;
reglas con **más de una** variable absorbente en un `Times`/`Plus`; opcionales;
las 20 condiciones más usadas; funciones auxiliares distintas a la derecha;
claves en preorden por regla. *Hecho cuando* la tabla está aquí y dice si D4
cubre ≥ 95 % del capítulo algebraico. Si no, D4 se revisa **antes** de la 3a.
- **2 · Un patrón posicional encaja, liga e instancia** · `ms-engineer` ·
`ms-reviewer`. Crate `ms-pattern`: `PatternNode`, `Template`, `Condition`,
`Verdict`, `Bindings` (≤ 16 ranuras), matcher posicional (no lineal, clases,
guardas) e instanciación con `eval`; `deny.toml` según D6. *Hecho cuando*:
proptest «encajar `P` contra `σ(P)` devuelve `σ`»; un test por guarda semántica
donde `Unknown` no dispara; la API de matching toma `&Arena`; `cargo deny check`
verde.
- **3a · Un patrón AC encaja con resto, en orden determinista** · `ms-engineer` ·
`ms-reviewer`. Orden de D4, tramos por búsqueda binaria, guardas en el
backtracking, presupuesto. *Hecho cuando*: (i) un oráculo de fuerza bruta (todas
las asignaciones, n ≤ 6) da **la misma primera ligadura**; (ii) la misma
expresión construida en dos órdenes da las mismas ligaduras; (iii) `u_ + v_ + w_`
contra 12 sumandos acaba en ligadura o en `MatchBudgetExhausted`, nunca colgado.
- **3b · `b_.` encaja con la forma degenerada** · `ms-engineer` · `ms-reviewer`.
Neutros de `Plus`, `Times` y exponente. *Hecho cuando* `(a_. + b_.*x_)^m_.` liga
lo esperado contra `x`, `3x`, `x+1` y `\left(2x+1\right)^{5}`, y el oráculo de 3a
sigue verde con opcionales.
- **4 · `rules!` acepta las tres formas** · `ms-builder` · `ms-reviewer`. Gramática
de D2, `#[on]`, `#[hide]`, emisión de tablas. Un doctest `compile_fail` por
error: variable sólo a la derecha, `us__` fuera de AC, dos restos en una
aplicación, guarda desconocida, > 16 variables. `derivative-variable` pasa a
forma 3 como prueba. *Hecho cuando* esos doctests pasan y el corpus da trazas
idénticas.
- **5 · El reescritor consulta la red y ninguna traza cambia** · `ms-engineer` ·
`ms-reviewer`. Constructor de la red (feature `build`), emisión desde el macro,
`RuleSet { rules, net }` y consulta en `rewrite.rs`; el barrido lineal queda como
referencia de tests y bench. Accesor en `ms-core` que da los hijos de un
`Canonical` como `Canonical`. *Hecho cuando*: proptest «las reglas que encajan
son las mismas por la red que por el barrido» sobre `RULES`; 112 casos con
trazas idénticas; `sweep` con 30 reglas no empeora > 5 % contra el worktree.
- **6 · Sabemos qué cuesta la red con 7000 reglas** · `ms-builder`. Generador en
`ms-cli` de N reglas con las formas del censo (izquierda y guardas reales,
derecha trivial), N = 300 · 3000 · 7000, en un bench aparte. *Hecho cuando* hay
tabla de: compilación de `ms-rules`, KB brotli por cada 1000 reglas, `sweep` con
red y lineal, y candidatas por consulta. **Puerta:** si (a) o (b) de §Escala
fallan, se rediseña la firma AC antes de la 8.
- **7 · Cada paso publica sus `bindings` y `/motor` los pinta** · `ms-builder` ·
`ms-reviewer`. `Step.bindings`, `BindingDoc`, `types.ts`, una línea «con u = …»
bajo el paso en `represent/toSteps.ts`, y `bindings` en la expectativa del corpus
para el criterio de E3. *Hecho cuando* `golden_result_doc` y `engine:browser`
pasan; el segundo ya falla si una ligadura sale como LaTeX crudo.
- **8 · Las reglas sintácticas son patrones** · `ms-engineer` · `ms-reviewer`.
Migración según D8. *Hecho cuando* los 112 casos dan trazas idénticas salvo
`bindings`, ninguna regla cambió de `soundness`, y el bench del criterio de E3 no
empeora > 10 % contra el worktree.
- **9 · Cierre de la pieza A** · `ms-builder`. Bench contra el worktree, `twiggy`,
`engine:gates`, `engine:browser`, y documentos: `00` y `02` (la red no está en
`build.rs` ni en `ms-core`), `01` §5 (la sintaxis real), la cabecera de
`result.rs` y `STATUS.md`. *Hecho cuando* el criterio de salida está en verde entero.

## Riesgos

| Riesgo | Respuesta | Se mide en |
|---|---|---|
| **El DSL no expresa Rubi y hay que rehacerlo con centenares de reglas encima** | Censo antes del matcher; D4 se revisa si cubre < 95 % | **1, lo primero** |
| El AC devuelve otra ligadura que la especificada, o explota | Oráculo de fuerza bruta; presupuesto contado con error explícito | 3a |
| La red descarta una regla que encajaba: un paso desaparece sin error | Sólo yerra por exceso (`Star`); proptest red ≡ barrido | 5 |
| Con Rubi casi todo es `Times` y la red filtra poco | Firma AC; precisión medida con formas reales | 6 |
| 7000 reglas revientan el WASM o la compilación | Tablas como datos (D1); KB por cada 1000 reglas | 6 |
| Migrar cambia una traza en silencio | Criterio byte a byte sobre los 112 casos | 4, 5, 8 |
| Colisión con la fase 7 de E3 en `result.rs`, `rewrite.rs` o el nombre `bindings` | Las fases 5, 7 y 8 esperan a su integración; nombre resuelto en D7 | — |
| La licencia de Rubi no cubre las reglas | Se comprueba antes de traer nada al repo | 1 |

## Invariantes y principios

**1 · Suposiciones:** `Verdict` sin conversión desde `bool` y guardas semánticas
sólo a través de `ms-assume` (D3). **2 · Traza:** una regla-patrón emite paso
como cualquier otra, `#[silent]` sigue siendo explícito, y el paso dice además
qué ligó. **3 · Verificación:** `ms-verify` no ve `ms-pattern`; `deny.toml` lo
impone. **4 · Frontera:** nada de esto sabe cómo se dibuja un paso. Y de
`01-rust-principles.md`: sin `_ =>` sobre `Head` al calcular claves (§1); el
matcher no escribe en la arena (§2, §7); sin `unwrap` (§6); `eval` y contadores
con aritmética comprobada (§9); cada fase con su proptest y el bench (§10).

## Integración (E4) — se diseña después

Sustitución, partes, la tabla de Rubi convertida, definidas y numéricas. Hereda
de aquí el DSL, la red, el censo de la fase 1 y la medida de la fase 6.
