target_sources(
    ${CORE_TARGET_NAME}
    PRIVATE value_wrapper.cpp
            value_wrapper_proto.cpp
            kv.cpp
            kv_delete_batch.hpp
            kv_prefix_batch.hpp
            kv_sql.cpp
)
