<p align="left">
  <a href="README.md"><img src="docs/media/readme/language-en.svg" alt="English" width="92" height="28"></a>
  <a href="README.jp.md"><img src="docs/media/readme/language-ja.svg" alt="日本語" width="92" height="28"></a>
</p>

<p align="center">
  <img src="docs/media/readme/backplane-banner.png" alt="Backplane, el estándar para CAD agéntico">
</p>

<p align="center">
  <strong>Espacio de trabajo de código abierto para el desarrollo de hardware con agentes.</strong><br>
  Tu agente edita archivos de KiCad, SolidCraft y FreeCAD mientras inspeccionas placas, esquemáticos, vistas 3D y ensamblajes mecánicos en vivo.
</p>

<p align="center">
  <a href="#instalación">Instalación</a> ·
  <a href="#inicio-rápido">Inicio rápido</a> ·
  <a href="#cad">CAD</a> ·
  <a href="#orquestación">Orquestación</a> ·
  <a href="#cómo-funciona">Cómo funciona</a> ·
  <a href="#documentación">Documentación</a> ·
  <a href="https://github.com/BackplaneWorks/Backplane/releases/latest">Versiones</a>
</p>

- **Tu agente, tu elección.** Claude Code, Codex, Grok, OpenCode, Muse Code, Antigravity, Pi y Oh My Pi en un solo espacio de trabajo.
- **Diseñado para CAD real.** [Backplane KiCad](https://github.com/BackplaneWorks/Backplane_KiCad) expone APIs IPC de placa y esquemático para agentes; **SolidCraft** embebido (y FreeCAD opcional) cubre el CAD mecánico paramétrico.
- **Historial y revisión de diseño.** Los cambios en placas y esquemáticos se guardan como puntos de control en git. Compara revisiones, rastrea redes a lo largo del historial y fija comentarios directamente en las piezas.
- **Escritorio, web y móvil.** Aplicación nativa de escritorio en GPUI, interfaz web y clientes nativos de iOS y Android conectados a un hub por máquina, con vinculación entre equipos por Tailscale.
- **Licencia MIT.** Creado y mantenido por ingenieros eléctricos.

<p align="center">
  <img src="docs/media/readme/royalblue-viewers-200.png" alt="RoyalBlue54L en los visores 3D, PCB y de esquemático de Backplane">
</p>

## Instalación

### macOS (Apple silicon)

Descarga [`backplane-v<version>-darwin-arm64.dmg`](https://github.com/BackplaneWorks/Backplane/releases/latest), ábrelo y arrastra **Backplane** a **Aplicaciones**. Expulsa la imagen de disco y abre **Backplane** desde Aplicaciones.

### Linux e instalación opcional por terminal en macOS

```sh
{ curl -fsSL https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh 2>/dev/null || wget -qO- https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh; } | sh
```

Después, inicia Backplane:
- **Linux:** ejecuta `backplane` (o abre **Backplane** desde el menú de aplicaciones).
- **macOS:** abre **Backplane** desde `~/Applications`, Spotlight o Launchpad.

### Todas las plataformas

| Plataforma | Requisitos | Instalación |
| --- | --- | --- |
| **Linux** (`x64`, `arm64`) | Linux con glibc | Comando de arriba, o descomprime [`backplane-v*-linux-<arch>-native.tar.gz`](https://github.com/BackplaneWorks/Backplane/releases/latest) tal cual |
| **macOS** (`arm64`) | Apple silicon (M1+), macOS 13+ (KiCad: 15+) | [`backplane-v<version>-darwin-arm64.dmg`](https://github.com/BackplaneWorks/Backplane/releases/latest) |
| **Windows** (`x64`, experimental) | Windows 10/11 + Git for Windows | Descarga [`Backplane-Setup.exe`](https://github.com/BackplaneWorks/Backplane/releases/latest) y ábrelo (0.17.5 y anteriores: extrae `backplane-v*-windows-x64-native.zip` completo y ejecuta `backplane-gpui.exe`) |
| **Android** | Dispositivo Android | Instala [`backplane-v*-android.apk`](https://github.com/BackplaneWorks/Backplane/releases/latest) y vincula desde **Ajustes → Dispositivos** |
| **iOS** | Xcode (compilación desde fuente) | Compila desde el código fuente ([guía de iOS](docs/ios-build.md)); TestFlight público pendiente de revisión en App Store |

**Primera ejecución:** El asistente inicial detecta las CLIs de agentes instaladas (o te permite instalar/conectar una), descarga automáticamente **Backplane KiCad** y ofrece instalación en un clic para **SolidCraft** (`v0.80.0`) y **FreeCAD** (también disponibles en **Ajustes → Editores**). Si la opción está disponible, se comparten recuentos de uso anónimos de forma predeterminada. Para desactivarla durante la configuración, elige **Más opciones → Compartir uso anónimo → Desactivado**. Después, ve a **Ajustes → Acerca de → Privacidad** ([telemetría](docs/telemetry.md)).

<details>
<summary>Notas por plataforma: Gatekeeper y permisos en macOS, instalación en Windows, servidor sin escritorio, desinstalación</summary>

- **macOS (solo Apple silicon — los Mac con Intel no son compatibles):**
  - Mientras Apple revisa la inscripción de la organización para Developer ID, las compilaciones llevan firma ad hoc y aún no están notarizadas. Si Gatekeeper bloquea una descarga de confianza, intenta abrir Backplane una vez y ve a **Configuración del Sistema → Privacidad y seguridad → Abrir de todos modos**.
  - La primera vez que accede a Documentos, Escritorio o Descargas, macOS pide permiso para **Backplane**. Si lo rechazaste, vuelve a activarlo en **Configuración del Sistema → Privacidad y seguridad → Archivos y carpetas**.
- **Windows:** `Backplane-Setup.exe` instala para tu usuario (sin administrador) en `%LOCALAPPDATA%\Backplane`, con acceso en el menú Inicio y actualizaciones automáticas, y abre Backplane. Windows SmartScreen puede mostrar una advertencia la primera vez porque las compilaciones aún no llevan firma Authenticode: **Más información → Ejecutar de todas formas**. Se desinstala desde **Configuración → Aplicaciones** de Windows.
- **Instalación sin escritorio / servidor (Linux y macOS):** Ejecuta el instalador con `BACKPLANE_NO_DESKTOP_APP=1` para instalar e iniciar solo el hub bajo el guardián.
- **Vincular teléfonos o navegadores remotos:** Abre **Ajustes → Dispositivos → Añadir un dispositivo** para obtener un enlace de vinculación, código QR o código corto.
- **Guía completa y desinstalación:** Consulta [docs/install.es.md](docs/install.es.md) (incluye [macOS](docs/install.es.md#macos-apple-silicon), [Windows](docs/install.es.md#windows-x64-experimental) y compilaciones nocturnas).

</details>

## Inicio rápido

1. Abre Backplane y añade una carpeta de proyecto: un proyecto de KiCad existente, un proyecto mecánico o una carpeta vacía.
2. Elige un agente, modelo y nivel de razonamiento debajo del compositor.
3. Pide una tarea: *«añade un LDO de 3.3 V y desacoplo al esquemático»*, *«revisa el DRC y corrígelo»* o *«diseña una carcasa en dos piezas para esta placa»*.
4. Sigue los cambios en vivo en las pestañas **Board**, **Schematic**, **3D** y **Mech**. Haz clic en componentes o redes para hacer *cross-probing* entre esquemático y placa, o clic derecho para enviar una ubicación directo al chat.

<p align="center">
  <img src="docs/media/readme/agent-setup-200.png" alt="Selector de proveedor, modelo y esfuerzo de razonamiento de Backplane" width="760">
</p>

## CAD

Los visores se actualizan en vivo a medida que tu agente edita el diseño.

- **Board, Schematic y 3D.** Esquemáticos jerárquicos, orden y nombres de capas de KiCad, *cross-probing* en vista dividida y rastreo de redes por color a lo largo del historial.
- **Backplane-eCAD.** Backplane KiCad es la opción predeterminada. Para probar el editor integrado experimental (nacido como un port del motor de placas y esquemáticos de KiCad a Blood, compatible con archivos de KiCad), elige **Ajustes → Laboratorio → Backplane-eCAD → Instalar** y confirma. Se instala junto a la versión normal. Para volver a ella, elige **Volver a** en la misma sección.
- **Mech (SolidCraft y FreeCAD).** **SolidCraft** embebido en escritorio para CAD paramétrico (instalación en un clic de `v0.80.0` en el asistente o en **Ajustes → Editores**) y visualización STEP/GLB en escritorio, web y teléfonos con `backplane-step2glb`. Los agentes crean y editan piezas `.sc`/`.solidcraft` mediante herramientas MCP `solidcraft_*` (o scripts de FreeCAD para `.FCStd`). Las carpetas solo mecánicas no necesitan proyecto de KiCad — consulta la [guía rápida mecánica](docs/mechanical.es.md).
- **Historial y revisión.** Compara revisiones por hoja y capa, fija comentarios en placa o esquemático, ejecuta comprobaciones de BOM/ERC/DRC y verifica Gerbers contra la netlist desde la pestaña **Review**.
- **Skills.** Incluye las skills de KiCad de [KiStack](https://github.com/BackplaneWorks/kistack) para esquemáticos, layout, huellas (*footprints*), BOM y exportaciones de fabricación.
- **Pedidos.** Cuando un diseño tiene archivo fab, **Buy it** abre un hilo que comprueba stock y preparación para fabricación y obtiene una cotización. Consulta [pedidos](docs/order.md).

<p align="center">
  <img src="docs/media/readme/cad/pad-workbar-detail-200.png" alt="Pad 1 de J2 en RoyalBlue54L y la red +BATT resaltados entre el esquemático y la placa">
</p>

<p align="center">
  <img src="docs/media/readme/cad/cm5-mech-200.png" alt="Ensamblaje de carcasa en el visor mecánico de Backplane junto al trabajo del agente">
</p>

## Orquestación

Los proyectos contienen hilos (*threads*). Los agentes pueden delegar en subagentes de otros proveedores, coordinarse en [enjambres](docs/SWARM.md) (*swarms*) entre pares sobre un tablero compartido y enviar mensajes a otros hilos. Un **uberbot** ofrece una interfaz principal sobre todos tus proyectos, hilos y bots persistentes.

En el escritorio, elige **Renombrar** en el menú del hilo para editar su título en la propia fila, también en **En ejecución** y **En espera**.

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/overview.png" alt="Vista general de Uberbot con proyectos, hilos y bots persistentes"><br>
      <sub>Vista general de Uberbot sobre proyectos, hilos y bots</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/delegation.png" alt="Un hilo coordinando subagentes de Claude y Grok"><br>
      <sub>Delegación entre proveedores con Claude y Grok</sub>
    </td>
  </tr>
</table>

### Catbots

Los catbots son agentes persistentes para trabajos continuos. Cada uno tiene webhooks y rutinas programadas, un **Mailroom** para entregas asíncronas y un **Space** donde el bot sirve una aplicación web persistente.

<p align="center">
  <img src="docs/media/readme/mailroom-200.png" alt="Mailroom de un catbot con conversaciones y un mensaje abierto">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/webhooks.png" alt="Pestaña de Webhooks de un catbot"><br>
      <sub>Webhooks y disparadores</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/space.png" alt="Mesa de control persistente en el Space de un catbot"><br>
      <sub>Panel persistente en Space</sub>
    </td>
  </tr>
</table>

## Otras funciones

- **Referencias cruzadas y enlaces.** Referencia hilos (`>`), salas (`#`), proyectos (`%`) y bots (`@`) desde el compositor, con enlaces clicables por todo el espacio de trabajo.
- **Terminales integradas.** Abre TUIs y consolas interactivas dentro de un hilo o acopladas junto a él.
- **Preguntas al margen con `/btw`.** Haz consultas rápidas sin contaminar el contexto del hilo principal.
- **Bóveda de secretos.** Los agentes usan claves API y tokens por nombre con `secret_run` sin ver jamás sus valores.
- **Flujo de trabajo integrado.** Dictado por voz, notificaciones push al teléfono y acciones de git, worktrees y PRs en cada hilo.

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/readme/features/inline-terminal-2x.png" alt="Archivo de solo lectura abierto en Neovim dentro de una terminal integrada"><br>
      <sub>Terminal integrada ejecutando Neovim</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/readme/features/btw-autocomplete-2x.png" alt="El comando btw para preguntas al margen en el compositor"><br>
      <sub>Pregunta al margen con <code>/btw</code> en el compositor</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/media/readme/reference-menus-200.png" alt="Menús de referencia de hilos, salas, proyectos y bots" width="640">
</p>

## Cómo funciona

Un hub en **Rust** (`backplane-hub`) corre por máquina, supervisado por el guardián `backplane` (`native/guard`). Gestiona el registro de eventos de solo adición, los procesos de agentes, el estado de git y worktrees, los observadores de archivos y los binarios auxiliares locales (`backplane-step2glb`, `backplane-browser`, `backplane-voice`).

La aplicación nativa de escritorio (**GPUI**, `native/gpui`), la interfaz web (`web/`) y los clientes nativos de **iOS** (SwiftUI) y **Android** (Jetpack Compose) se conectan a ese hub, y tus máquinas pueden vincularse directamente por Tailscale. Los agentes editan placas y esquemáticos mediante el servidor IPC de [Backplane KiCad](https://github.com/BackplaneWorks/Backplane_KiCad) y modelos mecánicos mediante el servidor MCP de SolidCraft.

## Documentación

| Tema | Guías |
| --- | --- |
| **Primeros pasos** | [Instalación](docs/install.es.md) · [Asistente inicial](docs/onboarding.md) · [Ajustes](docs/settings.md) · [Secretos](docs/secrets.md) · [Telemetría](docs/telemetry.md) |
| **CAD y fabricación** | [KiCad IPC](docs/kicad-ipc.md) · [CAD mecánico](docs/mechanical.es.md) · [Revisión de diseño](docs/design-review.md) · [Pedidos](docs/order.md) |
| **Orquestación** | [Bots, salas y rutinas](docs/bots.md) · [Enjambres](docs/SWARM.md) · [Uberbot](docs/uber.md) · [Git y worktrees](docs/git.md) · [Terminales](docs/terminal.md) · [Voz](docs/voice.md) |
| **Desarrollo** | [`AGENTS.md`](AGENTS.md) · [Hub API](docs/HUB-API.md) · [Protocolo móvil](docs/PHONE-DATA.md) · [Apps móviles](mobile/README.md) · [Compilación iOS](docs/ios-build.md) |

## Contribuir

Se agradecen *issues* y *pull requests*.

- **Requisitos:** **Rust** (`native/host`, `native/gpui`, `native/guard`, `native/voice`), **Bun** (cliente web `web/` y `tools/browser`), y opcionalmente **C++ / OpenCascade** (`native/step2glb`) o **Xcode / Android SDK** (`mobile/`).
- **Por dónde empezar:** Consulta [`AGENTS.md`](AGENTS.md) para el mapa del repositorio, los comandos de compilación/pruebas y las convenciones. Mira [desarrollo en paralelo](docs/SIDE-BY-SIDE.md), [recarga de desarrollo](docs/DEV-RELOAD.md) y la [guía móvil](mobile/README.md) para los flujos locales.

- **Backplane-eCAD**, el editor integrado compatible con KiCad, es una dependencia de Cargo alojada en [Git](https://github.com/BackplaneWorks/Backplane-eCAD). Sin acceso al repositorio, compila el cliente desde `native/gpui` con `../../scripts/cargo-q build --locked --no-default-features --config no-blood/config.toml`.

## Licencia

MIT. Consulta [LICENSE](LICENSE). El [fork de KiCad](https://github.com/BackplaneWorks/Backplane_KiCad) conserva la licencia de KiCad. Backplane-eCAD se distribuye bajo [GPL-3.0-or-later](deploy/licenses/kicad-blood/LICENSE). El conversor STEP (`native/step2glb`) enlaza Open CASCADE Technology (LGPL-2.1 con la excepción de Open CASCADE); consulta las [licencias de terceros](deploy/licenses/step2glb/NOTICE.md).

<p align="center">
  <img src="docs/media/readme/cad/cats-footer-200.png" alt="Tres gatos de Backplane" width="216" height="72">
</p>
