rootProject.name =
    if (providers.gradleProperty("libc").orElse("").get() == "musl") "ddnnife-musl" else "ddnnife"
