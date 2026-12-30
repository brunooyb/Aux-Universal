# Notas para trabajar en este proyecto

- Rust + Win32 directo, sin framework. `engine.rs`: reproductores (SMTC, volumen). `buttons.rs`: aleatorio y repetir
  pulsados en la ventana del reproductor. `panel.rs`, `gfx.rs`, `glass.rs`: dibujo. `main.rs`: ventanas y mensajes.
- Antes de compilar: `. .\scripts\env.ps1` desde `app`. Para publicar, siempre `Invoke-ReleaseBuild`: un
  `cargo build --release` normal deja rutas de tu PC dentro del `.exe`.
- Comprobar: `cargo clippy --all-targets -- -D warnings`, `cargo test` y `--preview` para ver cada pantalla.
- Rendimiento: `scripts\measure.ps1 -Que todo|sonando|fugas`, siempre con el binario de release y con el programa
  cerrado al compilar. Presupuesto: arranque < 2 s, CPU en reposo ≈ 0 %, memoria estable tras 150 aperturas,
  `.exe` < 1 MB (lo comprueba CI).
- La ventana del reproductor solo se lee con el panel abierto: es lo que mantiene el reposo en 0 %.
- No escribir en la ventana de un navegador: sus botones pueden ser de cualquier página.
- Todo texto visible va con `tr("inglés", "español")`; `AUX_LANG=en|es` lo fuerza en debug, también con `--preview`.
