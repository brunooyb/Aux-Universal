# Aux Universal

![Tu música, en la barra de tareas: el panel abierto y el reproductor en la barra](docs/images/promo-barra.png)

**[Descargar la última versión](https://github.com/brunooyb/Aux-Universal/releases/latest)** · Windows 11 · Gratis y de código abierto

Un reproductor pequeño en la barra de tareas de Windows 11 que controla **cualquier reproductor**: Spotify, Spotifast,
BitChord, el navegador y todo lo que aparezca en los controles multimedia de Windows.

*English: a fork of [Aux](https://github.com/ahizechi/Aux) that controls any player through Windows' media controls
instead of Spotify only. No account, no network access. The interface is in Spanish.*

![Un panel, todos tus reproductores: la lista de reproductores abiertos](docs/images/promo-reproductores.png)

![Hazlo tuyo: temas negro, cristal con color de portada y claro](docs/images/promo-temas.png)

**Fork no oficial de [Aux](https://github.com/ahizechi/Aux), de [ahizechi](https://github.com/ahizechi)**, autor del
diseño y de la mayor parte de la interfaz. Si solo usas Spotify, el original tiene además tus playlists y buscador.

## Qué cambia respecto de Aux

- Controla cualquier reproductor, con una lista de los que están abiertos para elegir cuál.
- Aleatorio y repetir también en reproductores que no los ofrecen a Windows.
- Tema negro puro. Interfaz en español.
- Sin inicio de sesión, playlists, buscador, instalador ni actualizaciones automáticas: Windows no comparte las
  playlists de los reproductores.

## Usarlo

Necesitas Windows 11. Descarga el `.exe` de **Releases**, guárdalo donde quieras y ábrelo. No está firmado, así que
Windows puede mostrar un aviso; la suma SHA-256 está junto a la descarga. Clic derecho en el reproductor para salir.

![Ajustes: tema, color, cristal e inicio con Windows](docs/images/ajustes.png)

## Aleatorio y repetir

| Reproductor | Aleatorio | Repetir |
|---|---|---|
| Spotify | Sí | Sí |
| Spotifast | Sí | Sí, después de que haya sonado algo |
| BitChord portable | Mezcla la cola una vez: no tiene encendido ni apagado | Sí, muestra el modo; si lo cambias en BitChord, puede tardar en verse |
| Navegador | No | Repite la canción, si la página permite adelantar |
| Otros | Si lo ofrecen a Windows o tienen un botón reconocible junto a anterior/siguiente | Igual, o repite la canción |

Con reproductores que no informan por dónde van (BitChord), el tiempo puede ser incorrecto si Aux Universal se abre a
mitad de una canción o si adelantas desde el reproductor.

## Privacidad

No se conecta a internet ni recopila nada. Lee lo que los reproductores comparten con Windows y, con el panel abierto,
busca los botones aleatorio y repetir en la ventana del reproductor (nunca en navegadores). De BitChord lee también el modo de repetir en su archivo de ajustes. Con **Cristal**, toma una
imagen del escritorio al abrir el panel, que queda solo en memoria. Guarda los ajustes en el registro.

## Rendimiento

Medido con `app/scripts/measure.ps1`: se ve en 78 ms, 0 % de CPU en reposo, 11,7 MB de memoria
privada (unos 22 MB tras abrir el panel) y 0,7 MB de `.exe`.

## Compilar

Necesitas [Rust](https://rustup.rs) (MSVC) y Visual Studio Build Tools con **Desarrollo para el escritorio con C++**.
En PowerShell, desde la carpeta `app`:

```powershell
. .\scripts\env.ps1
Invoke-ReleaseBuild
```

El programa queda en `app\target\release\aux-universal.exe`. `target\debug\aux-universal.exe --preview` (tras
`cargo build`) dibuja todas las pantallas con datos de ejemplo en `.tmp\preview`.

## Desinstalar

1. En **Ajustes**, desmarca **Iniciar con Windows** y presiona **Salir**.
2. Borra el `.exe`.
3. Borra la carpeta `%LOCALAPPDATA%\AuxUniversal` (solo existe si el programa registró algún fallo).
4. Borra la clave `HKEY_CURRENT_USER\Software\AuxUniversal` con `regedit`.

## Licencia

[MIT](LICENSE), la misma de Aux. La fuente [Geist](https://vercel.com/font) usa la
[SIL Open Font License](app/assets/Geist-OFL.txt).
