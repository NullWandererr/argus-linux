# Cómo colaborar en Argus Linux

[English](CONTRIBUTING.md) · **Español**

Esta guía corresponde a la preview privada para Debian y Bazzite. El equipo lleva en Obsidian el diario de uso y las pruebas pendientes. Si encuentras un fallo reproducible o quieres proponer un cambio de código, puedes documentarlo aquí.

[Instalar la preview](../packaging/linux/README.es.md) · [Qué está probado](README.es.md#estado-de-las-pruebas)

## Comunicar un fallo

Abre una incidencia por problema. Indica la revisión de Argus, la distribución, si usas Wayland o X11, la pantalla de la aplicación y los pasos para reproducirlo. Describe qué esperabas ver y qué ocurrió. Para un problema de gráficos, añade el modelo de GPU y si ocurrió después de suspender el equipo.

Por ejemplo, si una curva deja de actualizarse al reanudar, indica qué GPU tenías seleccionada, si su lectura numérica también se detuvo y si el resto de las curvas continuaron. Una captura recortada a esa tarjeta suele ser suficiente.

## Preparar un cambio

Abre una rama desde `main` y dedica cada solicitud de cambios a un solo problema. Explica qué parte del monitor cambia y cómo lo comprobaste. Para ajustes de interfaz, adjunta una captura de la ventana de Argus. Para rendimiento, compara ambas revisiones con la misma pestaña, duración y equipo, e indica si estás midiendo RSS o PSS.

Usa el formato de mensajes del repositorio, por ejemplo `fix(linux): restore GPU chart after resume`. Si utilizaste asistencia de IA para preparar el cambio, indica el modelo y qué partes verificaste personalmente. Si el cambio afecta a permisos, preferencias o al formato del historial, documenta también la transición desde la versión anterior.

### Comprobaciones locales

Necesitas Rust, un compilador C/C++ y las bibliotecas de desarrollo de Fontconfig, FreeType, Wayland, X11 y XKB. Desde la raíz del repositorio puedes compilar el monitor y probar el colector de Linux:

```sh
cargo build --locked -p argus --bin argus
cargo test --locked -p argus-core --test linux_snapshot
```

Para abrir tu compilación en una sesión gráfica, ejecuta `target/debug/argus`. Los [recorridos de interfaz](../tools/linux-probe/) también permiten probar controles y dispositivos en un escritorio virtual. En la solicitud, especifica qué recorridos realizaste y cualquier hardware que quede por comprobar.

Las contribuciones al port se distribuyen bajo la [licencia del proyecto](../LICENSE). Si el hallazgo afecta a la seguridad, consulta [cómo comunicarlo en privado](SECURITY.es.md).
