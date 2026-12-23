# Instalar Argus Linux en Debian y Bazzite

Argus Linux es una versión en desarrollo del administrador de tareas Argus para Windows. Puedes ver qué procesos consumen recursos y seguir la actividad de la CPU, la memoria, los discos, las interfaces de red y las GPU para las que el controlador proporciona lecturas.

El mismo instalador se ha probado en **Debian 13.8 y Bazzite 45**, ambos con KDE Plasma en equipos x86-64 (AMD o Intel). Necesitas Python 3. La instalación es por usuario y se hace sin `sudo`.

## Instalar

1. Guarda en una carpeta el **instalador** (termina en `.run`) y **su suma de verificación** (termina en `.run.sha256`). Si has recibido el instalador de la preview privada, usa esos dos archivos. Cuando se publique, estarán en **Releases → Assets** del repositorio de Argus Linux.
2. Abre una terminal en esa carpeta. Para la revisión `7921265c`, copia estas dos líneas. Si instalas otra revisión, cambia el nombre de la primera línea por el del archivo `.run` que hayas descargado.

   ```sh
   instalador='Argus-Linux-0.1.0-alpha.1-7921265c-debian-bazzite-x86_64.run'
   sha256sum --check "./$instalador.sha256" && sh "./$instalador"
   ```

   El instalador se ejecuta solo si la suma coincide. Si falla la comprobación, vuelve a descargar los dos archivos de la misma entrega.
3. Abre el menú de aplicaciones de KDE, busca **Argus** y pulsa **Intro**.

## Actualizar

Cierra Argus si está abierto y repite los pasos de instalación con los dos archivos de la nueva entrega. Al volver a abrirlo desde el menú, tendrás la nueva versión con tus preferencias e historial.

## Generar el paquete en GitHub

En la pestaña **Actions** del fork, elige **Package Linux preview**, pulsa **Run workflow** y selecciona la rama que quieres probar. Una ejecución correcta deja el instalador y su suma en el artefacto **Argus-Linux-x86_64**. Si descargas ese ZIP, extráelo y usa el nombre del archivo `.run` que contiene. El flujo compila en Ubuntu y genera un paquete con su propia suma.

El flujo se puede iniciar cuando el archivo del workflow está en la rama predeterminada del fork y GitHub Actions está habilitado.
