# Argus Linux

Monitor de procesos y rendimiento para el escritorio Linux. Parte de [Argus para Windows](https://github.com/Ray-lea/Argus) y adapta su interfaz en Rust y GPUI a los datos que Linux expone en `/proc` y `/sys`. Puedes pasar de un pico de CPU a los procesos que están activos, seguir el tráfico de una interfaz de red o consultar cada GPU por separado.

**Preview privada · 0.1.0-alpha.1 · Linux x86-64**

[Descargar la alfa](https://github.com/NullWandererr/argus-linux/releases/tag/linux-0.1.0-alpha.1) · [Guía de instalación](../packaging/linux/README.md) · [Estado de las pruebas](#estado-de-las-pruebas)

![Rendimiento de CPU en Argus Linux con una gráfica por cada uno de los 24 procesadores lógicos de un Ryzen 9 5900X](preview-linux/cpu.png)

## Qué puedes ver

- **Procesos.** Busca una aplicación, expande su árbol y sigue el uso de CPU y memoria del grupo o del proceso seleccionado.
- **Rendimiento.** Alterna entre el uso total de CPU y sus procesadores lógicos. Memoria muestra su distribución, cada disco tiene sus lecturas y escrituras y cada interfaz de red muestra recepción y envío.
- **GPU.** Abre la tarjeta de cada adaptador para ver su actividad. Las lecturas de memoria, temperatura y frecuencia dependen de lo que exponga el controlador.
- **Historial, servicios e inicio.** Consulta muestras anteriores, revisa servicios de systemd y gestiona las aplicaciones que arrancan con tu sesión.

<details>
<summary>Ver la pantalla de GPU en Linux</summary>

![Rendimiento de una GeForce RTX 3080 con memoria dedicada, temperatura, frecuencia y detalles del controlador](preview-linux/gpu.png)

</details>

## Instalar en Debian o Bazzite

Descarga el archivo `.run` y su `.run.sha256` de la [entrega privada](https://github.com/NullWandererr/argus-linux/releases/tag/linux-0.1.0-alpha.1). En la carpeta donde guardaste los dos archivos, ejecuta:

```sh
sha256sum -c Argus-Linux-0.1.0-alpha.1-f328aa54-debian-bazzite-x86_64.run.sha256 &&
  sh ./Argus-Linux-0.1.0-alpha.1-f328aa54-debian-bazzite-x86_64.run
```

Necesitas Python 3. El instalador funciona con tu usuario y añade **Argus** al menú de aplicaciones. Para actualizar una instalación anterior, cierra Argus, ejecuta el instalador y vuelve a abrirlo. Tus preferencias y tu historial se conservan.

## Estado de las pruebas

El instalador corresponde a [`f328aa54`](https://github.com/NullWandererr/argus-linux/commit/f328aa54d87dde5d918be47f58bfa287e756f34b). Las capturas muestran la interfaz Linux durante las pruebas de diciembre.

| Entorno | Qué se ha comprobado |
| --- | --- |
| Debian 13.8 · KDE · GTX 1060 | Instalación, actualización y seis recorridos de interfaz. Apertura en X11 y cambio de pestaña con OpenGL al retirar Vulkan en una prueba aislada. |
| Bazzite 45 · KDE · RTX 3080 | El mismo instalador, seis recorridos de interfaz y apertura en Wayland. |
| Portátil híbrido · Radeon 780M y RTX 5060 Laptop | Una revisión anterior mostró ambas GPU por separado. Queda repetir la prueba con esta alfa y comprobar la reanudación tras suspender. |

**Memoria.** En cuatro arranques comparables de la vista Procesos en Debian, con perfiles nuevos, la memoria proporcional (PSS) pasó de una media de 264,5 a 219,6 MiB tras ajustar el tamaño del logo y la inicialización de Vulkan. La cifra corresponde a esa prueba de arranque. El seguimiento de uso prolongado se revisará en el balance del 28 de diciembre de 2026.

## Código y créditos

El código del port y el historial de Argus están en este repositorio. Para compilar o repetir las pruebas, consulta la [guía de desarrollo](../docs-en/development/build.md) y los [recorridos de la interfaz Linux](../tools/linux-probe/). El [README del proyecto original en español](../readme/README.es.md) documenta la edición para Windows.

Proyecto original de **Ray-lea y los colaboradores de Argus**. Adaptación Linux mantenida en esta cuenta por **NullWandererr**. [Licencia AGPL-3.0-or-later](../LICENSE) · [Avisos de terceros](../THIRD-PARTY-NOTICES.txt).
