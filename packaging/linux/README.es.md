# Instalar Argus Linux en Debian y Bazzite

[English](README.md) · **Español**

Argus Linux es una versión en desarrollo del administrador de tareas Argus para Windows. Puedes ver qué procesos consumen recursos y seguir la actividad de la CPU, la memoria, los discos, las interfaces de red y las GPU para las que el controlador proporciona lecturas.

El mismo instalador se ha probado en **Debian 13.8 y Bazzite 45**, ambos con KDE Plasma en equipos x86-64 (AMD o Intel). Necesitas Python 3. La instalación es por usuario y se hace sin `sudo`.

## Instalar

1. Entra con una cuenta que tenga acceso a la [alfa privada para Debian y Bazzite](https://github.com/NullWandererr/argus-linux/releases/tag/linux-0.1.0-alpha.1). En **Assets**, descarga el instalador `.run` y su archivo `.run.sha256`. Guárdalos juntos en una carpeta vacía.
2. Abre una terminal en esa carpeta, que debe contener solo los dos archivos de la entrega, y ejecuta:

   ```sh
   sha256sum --check ./Argus-Linux-*.run.sha256 && sh ./Argus-Linux-*.run
   ```

   El instalador se ejecuta solo si la suma coincide. Si falla la comprobación, vuelve a descargar los dos archivos de la misma entrega.
3. Abre el menú de aplicaciones de KDE, busca **Argus** y pulsa **Intro**.

## Actualizar

Cierra Argus si está abierto y repite los pasos de instalación con los dos archivos de la nueva entrega. Al volver a abrirlo desde el menú, tendrás la nueva versión con tus preferencias e historial.

## Generar el paquete en GitHub

El instalador de esta alfa se compiló y se verificó en Debian. GitHub Actions está desactivado en el repositorio privado. El [flujo manual de Linux](../../.github/workflows/package-linux.yml) describe cómo se genera un paquete en Ubuntu. Un paquete generado allí tendría su propia suma y requeriría su propia verificación.
