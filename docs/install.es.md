<p align="left">
  <a href="install.md"><img src="media/readme/language-en.svg" alt="English" width="92" height="28"></a>
</p>

# Instalación

## Linux

```sh
{ curl -fsSL https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh 2>/dev/null || wget -qO- https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh; } | sh
"$HOME/.local/bin/backplane-app"
```

La línea usa `curl` si existe y `wget` si no (un escritorio Ubuntu estándar tiene `wget` y no `curl`; macOS tiene `curl` y no `wget`); el instalador descarga con el que encuentre, igual que la instalación de KiCad.

x64 y arm64. Despliega la publicación para el guardián (`docs/deploy.md`): la compilación en `~/.local/share/backplane/builds/<tag>/`, `CURRENT` nombrando la que se ejecuta, y el guardián en `~/.local/share/backplane/backplane`, enlazado como `backplane` en `~/.local/bin` junto a `backplane-app` (la aplicación de escritorio). Añade Backplane a tu menú de aplicaciones; en macOS como Backplane.app en `~/Applications` (`BACKPLANE_NO_DESKTOP=1` lo omite). La aplicación de escritorio inicia el hub de su carpeta de datos bajo el guardián, que lo mantiene al día desde publicaciones firmadas, pone cada nueva compilación en periodo de prueba y vuelve atrás cuando una falla (`backplane hub status`, `restart`, `rollback`). `BACKPLANE_NO_DESKTOP_APP=1` instala solo el hub e inicia el guardián de inmediato (carpeta de datos `BACKPLANE_HOME`, por defecto `~/.backplane/hub`; puerto `BACKPLANE_PORT`, por defecto el primero libre desde 3800); `BACKPLANE_START=1` también lo inicia con la aplicación de escritorio. Vuelve a ejecutar el instalador mientras el guardián corre y le entregará la nueva compilación al guardián, en periodo de prueba. Añade `~/.local/bin` a tu `PATH` si se te pide.

Si la aplicación de escritorio usa el hub de otro ordenador, **Ajustes → Acerca de** muestra las dos versiones. Allí puedes consultar el canal de actualización y pulsar **Comprobar ahora** cuando esté disponible.

## macOS (Apple silicon)

Backplane se ejecuta en Mac con Apple silicon (M1 o posterior) y macOS 13 o posterior; los Mac con Intel no son compatibles, y el instalador lo indica si se ejecuta en uno. El Backplane KiCad que instala necesita macOS 15 o posterior; en un macOS anterior, Ajustes → Editores indica el motivo.

Descarga [`backplane-v<version>-darwin-arm64.dmg`](https://github.com/BackplaneWorks/Backplane/releases/latest), ábrelo y arrastra **Backplane** a **Aplicaciones**. Expulsa la imagen de disco y abre **Backplane** desde Aplicaciones.

Si no tienes permiso para escribir en Aplicaciones, usa `~/Applications`. Al abrirse por primera vez, la app instala la versión incluida en `~/.local/share/backplane/builds/<tag>` y añade `backplane` y `backplane-app` a `~/.local/bin`. No requiere terminal ni contraseña de administrador. Una imagen más reciente puede actualizar la instalación. Si `CURRENT` ya apunta a una versión igual o posterior, se abre esa versión. Las actualizaciones automáticas conservan la app y su identidad para los permisos de macOS. La carpeta predeterminada del hub es `~/Library/Application Support/Backplane/hub`.

Para instalar desde la terminal o en un servidor, usa el [comando de Linux](#linux). En macOS, `install.sh` instala un lanzador en `~/Applications` salvo que indiques `BACKPLANE_NO_DESKTOP=1`. Usa `BACKPLANE_NO_DESKTOP_APP=1` para instalar solo el hub. El instalador y la app admiten `BACKPLANE_PREFIX` y `BACKPLANE_BIN`.

**Documentos, Escritorio y Descargas.** La primera vez que Backplane abre una de ellas (un proyecto que añadas ahí, o el selector de carpetas al entrar), macOS pregunta si *Backplane* tiene permiso; el hub, el guardián y los agentes se ejecutan bajo esa respuesta. Permítelo y el proyecto se abre. Si elegiste No permitir, Backplane lo indica en el selector o en la pestaña Archivos («macOS no ha dado acceso a Backplane a Documentos: permítelo en Configuración del Sistema → Privacidad y seguridad → Archivos y carpetas»): activa Backplane ahí, bajo Carpeta Documentos, e inténtalo de nuevo. Si se inicia desde una terminal (`backplane-app`), macOS pregunta para la terminal en su lugar.

<details>
<summary>Gatekeeper</summary>

Mientras Apple revisa la inscripción de la organización para Developer ID, las compilaciones llevan firma ad hoc y aún no están notarizadas. Si Gatekeeper bloquea una descarga de confianza, intenta abrir Backplane una vez y ve a **Configuración del Sistema → Privacidad y seguridad → Abrir de todos modos**.

</details>

## Windows (x64, experimental)

Descarga `Backplane-Setup.exe` de la [última publicación](https://github.com/BackplaneWorks/Backplane/releases/latest) y ábrelo. Instala para tu usuario, sin permisos de administrador y sin nada que elegir, y abre Backplane. El instalador aún no está firmado, así que Windows SmartScreen avisa la primera vez: **Más información → Ejecutar de todas formas**. `Backplane-Setup.exe /S` instala en silencio y no abre nada. Se necesita Git for Windows (mira abajo).

Para quitarlo: **Configuración → Aplicaciones → Backplane → Desinstalar** en Windows. Detiene el hub y los agentes en marcha y quita Backplane con el KiCad y el SolidCraft que instaló. Tus proyectos, hilos y ajustes permanecen en la carpeta de datos del hub (abajo). Con `BACKPLANE_PREFIX` definido (abajo), el instalador usa esa carpeta.

### Desde el zip

Las publicaciones hasta la 0.17.5 no tienen instalador; el zip es también lo que usan las actualizaciones de Backplane. Descarga `backplane-<tag>-windows-x64-native.zip`, extrae **todo** el archivo en una carpeta y ejecuta `backplane-gpui.exe`. El ejecutable aún no está firmado, así que Windows SmartScreen avisa la primera vez (mira abajo). La primera ejecución pregunta **¿Instalar Backplane en %LOCALAPPDATA%\Backplane? (necesario para actualizaciones)**: Instalar copia la publicación en `<prefix>\builds\<tag>`, coloca el guardián (`backplane.exe`, que actualiza, reinicia y revierte el hub) en `<prefix>`, añade **Backplane** al menú Inicio y arranca desde allí; después puedes borrar la carpeta que extrajiste. Ahora no lo ejecuta desde la carpeta extraída, sin actualizaciones, y pregunta de nuevo la próxima vez. Se necesita Git for Windows (los comandos de shell del hub usan su `sh`); usa la configuración inicial para las CLI de agente y Ajustes → Editores para KiCad y FreeCAD. Cerrar la ventana deja el hub ejecutándose.

Para mover las compilaciones, actualizaciones, runtimes gestionados (KiCad, SolidCraft, tscircuit), herramientas, descargas, cachés y el perfil CEF del navegador de escritorio fuera de `C:`, define `BACKPLANE_PREFIX` con una carpeta absoluta dedicada de Windows (por ejemplo `D:\Backplane`, no una raíz de disco ni una carpeta compartida) antes de instalar y ejecutar, o instala con `backplane-gpui.exe --install D:\Backplane` e inicia `D:\Backplane\backplane.exe` (pasar una carpeta personalizada a `--install` no modifica el acceso del menú Inicio; define `BACKPLANE_PREFIX` y ejecuta `--install` sin argumento, o usa el aviso inicial de instalación, para actualizarlo también). Por defecto `BACKPLANE_PREFIX` es `%LOCALAPPDATA%\Backplane`, separado de `BACKPLANE_HOME` (la carpeta de datos del hub y su perfil del navegador, por defecto `%APPDATA%\Backplane\hub`). Para reubicar una instalación existente, detén el hub en ejecución (`backplane.exe hub stop`), instala en la nueva ruta (con `BACKPLANE_PREFIX` definido para actualizar el acceso del menú Inicio) e inicia `<nueva-ruta>\backplane.exe` para que el guardián, las actualizaciones y los runtimes usen la nueva carpeta.

Consulta [Desinstalar Backplane](#desinstalar-backplane) antes de quitar archivos.

## Desde 0.14

Cierra 0.14 e instala Backplane como se indica arriba. En el mismo ordenador abre **Ajustes → Acerca de → Configuración y migración → Importar desde 0.14**. Elige **Contar** y después **Importar** para copiar tu trabajo sin claves ni sesiones. Consulta [qué se importa](IMPORT-0.14.md). Vuelve a vincular los demás ordenadores en **Ajustes → Máquinas**.

## Qué contiene el archivo de cada plataforma

Cada archivo contiene el hub, el cliente de escritorio, el guardián, `backplane-voice` (dictado), `backplane-browser` (el asistente de la pestaña Navegador), `backplane-step2glb` (STEP a GLB con OpenCascade, de forma nativa: sin necesitar FreeCAD) y `assets/` con los íconos y modelos de gatos generados; `release.yml` falla si falta cualquiera. El cliente también incluye Chromium embebido (feature `cef`) con su runtime al lado: en Linux `libcef.so`, los archivos `.pak`, `icudtl.dat`, `v8_context_snapshot.bin` y `locales/`; en Windows lo mismo con `libcef.dll` y `chrome_elf.dll`; en macOS `Chromium Embedded Framework.framework` y las apps auxiliares `Backplane Helper*.app`, junto al cliente. El archivo de macOS también incluye `Backplane.app` (`Contents/MacOS/Backplane`, el lanzador; `Contents/Info.plist`, bundle id `works.backplane.gpui`; `Contents/Resources/Backplane.icns`; firmado ad hoc), que `install.sh` copia a `~/Applications`; `release.yml` verifica que esté ahí y firmado, y que cada Mach-O en el archivo pida como máximo macOS 13.0. La pestaña Navegador es ese Chromium dentro de la ventana en cada plataforma.

## Teléfonos

- **iOS:** las invitaciones públicas de TestFlight aún no están abiertas (las compilaciones son internas mientras está pendiente la revisión de App Store). Hasta que la distribución pública en TestFlight o App Store esté disponible, puedes compilar e instalar la app en tu propio iPhone desde el código fuente con Xcode (sirve una cuenta gratuita de Apple, refirmando cada 7 días, o una cuenta de pago de Apple Developer) — consulta [docs/ios-build.md](ios-build.md).
- **Android:** descarga el APK firmado desde la publicación e instálalo.

Para vincular un teléfono u otro navegador, abre **Ajustes → Máquinas → Añadir un dispositivo** y usa el enlace de vinculación, el código QR o el código corto. El mismo menú lista los dispositivos vinculados y los revoca.

## Primera ejecución

Necesitas al menos una CLI de agente (`claude`, `codex`, `grok` o `muse`; Antigravity se instala desde Ajustes), KiCad para trabajar con placas y FreeCAD para trabajo mecánico. Un agente ve un esquemático o una placa en 2D como imagen (`viewer_render`) sin instalar nada más: la dibuja el hub. Solo para un dibujo que el hub no pueda hacer usa un conversor de SVG, si hay uno en su `PATH`: `rsvg-convert`, `resvg`, CairoSVG para Python 3, Inkscape o ImageMagick. `BACKPLANE_SVG_BUILTIN=0` en el entorno del hub usa solo esos.

**Recuentos de uso anónimos.** En las versiones que pueden enviarlos, el envío está activado de forma predeterminada. Para desactivarlo antes de terminar, elige **Más opciones → Compartir uso anónimo → Desactivado** en el primer paso. Si lo dejas activado, el envío puede empezar al terminar la configuración, aunque nunca abras Más opciones. En una instalación existente puede empezar en cuanto cualquier cliente muestre el aviso único, antes de que respondas. Puedes desactivarlo en cualquier momento en **Ajustes → Acerca de → Privacidad → Compartir uso anónimo**. Consulta [telemetría](telemetry.md).

Trata los enlaces de vinculación y los códigos QR como credenciales. La vinculación en navegador intercambia el fragmento por una cookie HttpOnly, SameSite=Strict (Secure sobre HTTPS), y luego elimina el fragmento; los tokens existentes del navegador migran fuera de local storage tras un intercambio exitoso. Los clientes nativos de teléfono conservan su protocolo de enlace de vinculación. Cada cliente necesita la credencial de vinculación, también en esta máquina: la app de escritorio lee el token del hub desde su carpeta de datos (`<home>/token`, legible solo por tu usuario), y un navegador en esta máquina se vincula como cualquier otro (un enlace de vinculación desde Ajustes, o `backplane` abriéndolo en una instalación sin la app de escritorio). Acceso completo (*Full Access*) ejecuta las herramientas del agente con el acceso de tu usuario; elige un modo de permisos más restrictivo en el hilo cuando lo desees. La vinculación controla el acceso al hub y no proporciona aislamiento del SO para un agente con Acceso completo.

El hub conserva el archivo `<home>/token` existente byte a byte, incluido un enlace simbólico a un archivo regular. Como antes, los espacios en blanco alrededor se ignoran al vincular. Los archivos de token vacíos, ilegibles o no regulares detienen el arranque con un error en lugar de generar un reemplazo. Restaura el token original desde una copia de seguridad para conservar los clientes vinculados. En Unix el archivo abierto se restringe al modo 0600; en Windows el control de acceso proviene de la ACL de la carpeta home; los bits de modo POSIX no establecen una ACL privada en Windows.

Un token faltante se crea de forma exclusiva con modo 0600, sin requerir enlaces duros. Una creación interrumpida deja `token.backplane-creating` y rechaza el arranque. Conserva ambos archivos y recupera la credencial original antes de resolver ese marcador; no borres un token existente para silenciar el error. El bloqueo normal de la carpeta home serializa el arranque. Los sistemas de archivos deben admitir creación exclusiva y vaciado a disco (*file flushing*); en Unix también se comprueba el vaciado de directorio. La durabilidad ante cortes de energía en Windows, el comportamiento nativo de ACL y las garantías de sistemas de archivos en red requieren validación por plataforma.

## Desinstalar Backplane

Guarda el trabajo y espera a que terminen las tareas en segundo plano. Usa **Quit Backplane** en la bandeja o la barra de menús. Cerrar la ventana deja el hub en marcha. Para detener un hub local desde la terminal, usa `backplane hub stop` antes de quitar el programa. En Windows puedes ejecutar `"%LOCALAPPDATA%\Backplane\backplane.exe" hub stop` en el símbolo del sistema si lo instalaste allí, o el mismo comando con tu carpeta de `BACKPLANE_PREFIX`.

**Conserva tus datos.** Los proyectos quedan en las carpetas que elegiste. El hub guarda los hilos, ajustes y claves en `~/.backplane/hub` (Linux), `~/Library/Application Support/Backplane/hub` (macOS), `%APPDATA%\Backplane\hub` (Windows) o tu carpeta personalizada `BACKPLANE_HOME`. Al reinstalar, usa la misma carpeta para recuperar esos datos. Conserva también la configuración de la ventana y los borradores, en Windows en `%APPDATA%\backplane-gpui`.

Comprueba cada ruta antes de mover archivos a la papelera. Si compartes una carpeta con otros programas o con tus propios archivos, quita solo los elementos que reconozcas como parte de la instalación.

- **AUR**. Usa el gestor de paquetes.
- **Windows**. Si instalaste con `Backplane-Setup.exe`, usa **Configuración → Aplicaciones → Backplane → Desinstalar**, que conserva tus datos y la carpeta `altium` si existe. La instalación desde el ZIP no aparece allí. Quita el acceso `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Backplane.lnk` y los archivos del programa en `%LOCALAPPDATA%\Backplane` o en tu carpeta de `BACKPLANE_PREFIX`. Si esa carpeta contiene archivos de otros programas, quita solo los de Backplane: `builds`, `CURRENT`, `BAD`, `app-update`, `backplane.exe`, `kicad`, `solidcraft`, `tscircuit`, `tools`, `downloads`, `altium`, `cache`, `cef-gpui-profile`, `cef-runtime`, `chrome`, `toast-icon.png`. Revisa aparte la carpeta donde extrajiste el ZIP.
- **macOS**. Mueve Backplane.app desde Aplicaciones o `~/Applications` a la papelera. Queda la instalación de usuario del paso siguiente.
- **Linux y macOS**. Revisa `~/.local/share/backplane` (programa y versiones), `~/.local/bin/backplane` y `~/.local/bin/backplane-app`. En Linux revisa también `~/.local/share/applications/backplane.desktop` y `~/.local/share/icons/hicolor/scalable/apps/backplane-desktop.svg`. Si personalizaste la instalación, busca esos elementos en las rutas de `BACKPLANE_PREFIX`, `BACKPLANE_BIN` y `XDG_DATA_HOME`.

Solo para la instalación predeterminada de Linux o macOS, comprueba que estas rutas solo contienen archivos del instalador. Estos comandos eliminan todas las versiones instaladas. Si elegiste una carpeta personalizada o compartes alguna de estas rutas, revísala a mano y quita solo los archivos que reconozcas como parte de Backplane.

```sh
rm -rf ~/.local/share/backplane/builds
rm -f ~/.local/share/backplane/CURRENT ~/.local/share/backplane/backplane
rm -f ~/.local/bin/backplane ~/.local/bin/backplane-app
```

Solo en Linux, quita también la entrada del menú y el icono predeterminados.

```sh
rm -f ~/.local/share/applications/backplane.desktop
rm -f ~/.local/share/icons/hicolor/scalable/apps/backplane-desktop.svg
```

## Solución de problemas

**Linux: agentes y scopes de memoria.** En Linux el hub inicia cada agente, cada tarea `work_run`, el KiCad embebido y el asistente de navegador en su propio scope de systemd (`systemd-run --user --scope`), de modo que un proceso desbocado muera solo y no junto con el hub (`docs/HUB-RESILIENCE.md`). Al arrancar, el hub crea un scope de prueba y conserva solo las propiedades que tu systemd acepta: systemd admite `OOMPolicy` en un scope desde la versión 253, y en la 252 solo desde una revisión posterior (la 252.39 de Debian 12 lo incluye; la 249 de Ubuntu 22.04, 247 de Debian 11, 245 de Ubuntu 20.04 y 241 de Debian 10 no la tienen y nunca se les pide), y systemd anterior a 248 no tiene `ManagedOOMPreference`. El registro del hub indica lo que encontró, por ejemplo `memscope: agents and jobs run in scopes of their own in bpagent.slice (...; systemd 249; without OOMPolicy=continue (not supported here))`. Donde no se puede crear ningún scope (sin `systemd-run`, sin bus de sesión de usuario, sin systemd de usuario como en muchos contenedores y WSL, o una distribución sin systemd), los agentes arrancan sin uno y el registro lo indica una vez: `memscope: off (...)`. Si un arranque con scope aún falla (el gestor de usuario desapareció), ese agente vuelve a arrancar sin scope, y todos los siguientes también hasta que el hub se reinicie. 0.16.0 no tenía esto, y en esos sistemas cada turno fallaba con «agent exited with code 1» o `Unknown assignment: OOMPolicy=continue`.

`BACKPLANE_NO_SCOPE=1` desactiva los scopes manualmente (`BACKPLANE_NO_SCOPE=1 backplane-app`, o en el entorno con el que el guardián inicia el hub). Ya no deberías necesitarlo; si lo necesitas, por favor reporta las líneas `memscope:` del registro del hub.

Las compilaciones nocturnas (*nightly*) de `main` son versiones preliminares en la página de [Releases](https://github.com/BackplaneWorks/Backplane/releases), cada una con su propio instalador: `{ curl -fsSL https://github.com/BackplaneWorks/Backplane/releases/download/<tag>/install.sh 2>/dev/null || wget -qO- https://github.com/BackplaneWorks/Backplane/releases/download/<tag>/install.sh; } | sh`.
